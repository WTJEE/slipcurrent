# Changed dependency

`gpui_platform_windows` 0.3.0 is from crates.io (Apache-2.0, by the GPUI authors). The thread that
asks windows for a frame on every vsync now sleeps while nothing moves. The new part is
`src/calm.rs`; the places that use it say `crate::calm::`. A hidden or minimized window no longer
keeps that thread awake. Everything else is as it was.
