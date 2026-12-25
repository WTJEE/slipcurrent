"""Keeps the points that say most and writes them as 10 bytes each: place, normal, weight."""
import numpy as np,sys
z=np.load(sys.argv[1]); p,n,c=z["p"],z["n"],z["c"]; N=int(sys.argv[3]); rng=np.random.default_rng(3)
crease=np.clip(np.abs(c-np.median(c))/.5,0,1)
face=(p[:,2]>.30)&(p[:,1]<.42)&(p[:,1]>-1)&(np.abs(p[:,0])<.5)
hair=~face&(p[:,1]>-.45)
chance=np.where(face,.9+2.6*crease,np.where(hair,.35+.75*crease,.55)); keep=rng.random(len(p))**(1/chance); i=np.argsort(-keep)[:N]; i=i[rng.permutation(len(i))]
w=np.where(face,.55+.45*crease,.35+.45*crease)
# The nostrils are small and dense; the eyes and the mouth should be seen first.
w[face&(np.abs(p[:,0])<.17)&(p[:,1]>-.47)&(p[:,1]<-.27)]*=.5
w[face&(np.abs(p[:,0])<.42)&(p[:,1]>-.16)&(p[:,1]<.19)]*=1.3
w[face&(np.abs(p[:,0])<.22)&(p[:,1]>-.70)&(p[:,1]<-.52)]*=1.4
w=np.clip(w,0,1)
o=np.zeros(len(i),dtype=[("p","<i2",3),("n","i1",3),("w","u1")]); o["p"]=np.round((p[i]-[0,-.05,0])*16000).clip(-32767,32767); o["n"]=np.round(n[i]*127); o["w"]=np.round(w[i]*255)
o.tofile(sys.argv[2]); print(len(i),o.nbytes,face[i].mean())
