//! WASAPI output. Exclusive mode hands samples straight to the driver at the
//! track's own rate; shared mode is the polite fallback.

use super::dsp::Sample;
use anyhow::{Result, anyhow};
use wasapi::*;

#[derive(Clone, Debug, PartialEq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
}

pub fn devices() -> Result<Vec<DeviceInfo>> {
    let _ = initialize_mta();
    let e = DeviceEnumerator::new()?;
    let mut out = vec![];
    for d in &e.get_device_collection(Direction::Render)? {
        let d = d?;
        out.push(DeviceInfo { id: d.get_id()?, name: d.get_friendlyname()? });
    }
    Ok(out)
}

pub struct Output {
    client: AudioClient,
    render: AudioRenderClient,
    event: Handle,
    pub rate: u32,
    pub channels: usize,
    pub sample: Sample,
    pub exclusive: bool,
    pub device: String,
    pub period_frames: usize,
}

const INTS: [(usize, usize); 4] = [(32, 32), (32, 24), (24, 24), (16, 16)];

/// Rates to try in exclusive mode, best first. Integer multiples come before
/// anything else because converting between them is the least invasive.
pub fn rate_candidates(src: u32, upsample: bool) -> Vec<u32> {
    let mut multiples: Vec<u32> = [2, 4, 8].iter().map(|m| src * m).filter(|r| *r <= 384_000).collect();
    let mut v = vec![src];
    if upsample {
        multiples.reverse();
        multiples.append(&mut v);
        v = multiples;
    } else {
        v.append(&mut multiples);
    }
    v.extend([src / 2, src / 4].iter().filter(|r| **r >= 44_100));
    v.extend([192_000, 96_000, 48_000, 44_100]);
    let mut seen = std::collections::HashSet::new();
    v.retain(|r| seen.insert(*r));
    v
}

impl Output {
    pub fn open(device_id: Option<&str>, src_rate: u32, exclusive: bool, upsample: bool) -> Result<(Self, Option<String>)> {
        let e = DeviceEnumerator::new()?;
        let device = match device_id.map(|id| e.get_device(id)) {
            Some(Ok(d)) if d.get_state().is_ok_and(|s| s == DeviceState::Active) => d,
            _ => e.get_default_device(Direction::Render)?,
        };
        let name = device.get_friendlyname().unwrap_or_default();
        let mut why = None;
        if exclusive {
            match Self::open_exclusive(&device, &name, src_rate, upsample) {
                Ok(o) => return Ok((o, None)),
                Err(e) => why = Some(e.to_string()),
            }
        }
        Ok((Self::open_shared(&device, &name)?, why))
    }

    fn open_exclusive(device: &Device, name: &str, src_rate: u32, upsample: bool) -> Result<Self> {
        let probe = device.get_iaudioclient()?;
        let mut last = anyhow!("The device doesn't support exclusive mode for this format");
        for rate in rate_candidates(src_rate, upsample) {
            for (store, valid) in INTS {
                let want = WaveFormat::new(store, valid, SampleType::Int, rate as usize, 2, None);
                let Ok(fmt) = probe.is_supported_exclusive_with_quirks(&want) else { continue };
                match Self::init_exclusive(device, name, &fmt, rate, store as u8, valid as u8) {
                    Ok(o) => return Ok(o),
                    Err(e) => {
                        let busy = matches!(e.downcast_ref::<WasapiError>(), Some(WasapiError::Windows(w))
                            if matches!(w.code().0 as u32, 0x8889_000A | 0x8889_000E));
                        if busy {
                            return Err(anyhow!("Another app is using the device, or Windows blocks exclusive mode"));
                        }
                        last = e;
                    }
                }
            }
        }
        Err(last)
    }

    fn init_exclusive(device: &Device, name: &str, fmt: &WaveFormat, rate: u32, store: u8, valid: u8) -> Result<Self> {
        let mut client = device.get_iaudioclient()?;
        let (default, _) = client.get_device_period()?;
        // 20 ms gives headroom against scheduling hiccups; latency is irrelevant for music.
        for wanted in [default.max(200_000), default] {
            let period = client.calculate_aligned_period_near(wanted, Some(128), fmt)?;
            let mode = |p| StreamMode::EventsExclusive { period_hns: p };
            let mut result = client.initialize_client(fmt, Direction::Render, mode(period), None);
            if let Err(WasapiError::Windows(w)) = &result
                && w.code().0 as u32 == 0x8889_0019
            {
                // Buffer not aligned: ask for the size the driver would accept and retry.
                let aligned = calculate_period_100ns(client.get_buffer_size()? as i64, rate as i64);
                client = device.get_iaudioclient()?;
                result = client.initialize_client(fmt, Direction::Render, mode(aligned), None);
            }
            match result {
                Ok(()) => {
                    return Self::finish(client, name, rate, 2, Sample::Int { store, valid }, true);
                }
                Err(e) if wanted == default => return Err(e.into()),
                Err(_) => client = device.get_iaudioclient()?,
            }
        }
        unreachable!()
    }

    fn open_shared(device: &Device, name: &str) -> Result<Self> {
        let mut client = device.get_iaudioclient()?;
        let mix = client.get_mixformat()?;
        let (rate, channels) = (mix.get_samplespersec(), mix.get_nchannels() as usize);
        let fmt = WaveFormat::new(32, 32, SampleType::Float, rate as usize, channels, Some(mix.get_dwchannelmask()));
        let mode = StreamMode::EventsShared { autoconvert: false, buffer_duration_hns: 400_000 };
        client.initialize_client(&fmt, Direction::Render, mode, None)?;
        Self::finish(client, name, rate, channels, Sample::Float32, false)
    }

    fn finish(client: AudioClient, name: &str, rate: u32, channels: usize, sample: Sample, exclusive: bool) -> Result<Self> {
        let event = client.set_get_eventhandle()?;
        let render = client.get_audiorenderclient()?;
        let period_frames = client.get_buffer_size()? as usize;
        Ok(Self { client, render, event, rate, channels, sample, exclusive, device: name.into(), period_frames })
    }

    pub fn writable(&self) -> Result<usize> {
        Ok(self.client.get_available_space_in_frames()? as usize)
    }
    pub fn write(&self, data: &[u8]) -> Result<()> {
        Ok(self.render.write_to_device(data, None)?)
    }
    pub fn start(&self) -> Result<()> {
        Ok(self.client.start_stream()?)
    }
    pub fn stop(&self) {
        let _ = self.client.stop_stream();
        let _ = self.client.reset_stream();
    }
    pub fn wait(&self) -> bool {
        self.event.wait_for_event(1000).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Asks drivers what they accept without opening a stream, so nothing is interrupted.
    #[test]
    #[ignore = "needs audio hardware"]
    fn list_exclusive_formats() {
        let _ = initialize_mta();
        let e = DeviceEnumerator::new().unwrap();
        for d in &e.get_device_collection(Direction::Render).unwrap() {
            let d = d.unwrap();
            let c = d.get_iaudioclient().unwrap();
            println!("{} (mix {} Hz)", d.get_friendlyname().unwrap(), c.get_mixformat().unwrap().get_samplespersec());
            for rate in [44_100, 48_000, 88_200, 96_000, 176_400, 192_000] {
                let ok: Vec<_> = INTS.iter().filter(|(s, v)| c.is_supported_exclusive_with_quirks(&WaveFormat::new(*s, *v, SampleType::Int, rate, 2, None)).is_ok()).collect();
                println!("  {rate}: {ok:?}");
            }
        }
    }

    #[test]
    fn native_rate_first_then_same_family() {
        assert_eq!(rate_candidates(44_100, false)[..3], [44_100, 88_200, 176_400]);
        assert_eq!(rate_candidates(44_100, true)[..2], [352_800, 176_400]);
        assert_eq!(rate_candidates(192_000, false)[..2], [192_000, 384_000]);
    }
}
