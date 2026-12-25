"""Scatters points over a sculpture (glTF buffer and normal map of Marble Bust 01) and notes
which way the marble faces at each and how much detail there is. `thin.py` picks from them.
Usage: points.py MODEL.bin NORMALS.jpg OUT (writes OUT.npz)"""
import numpy as np,sys
from PIL import Image
from scipy.ndimage import gaussian_filter,map_coordinates
raw=open(sys.argv[1],"rb").read(); V=9746
P=np.frombuffer(raw,"<f4",V*3,0).reshape(-1,3).astype(float); N=np.frombuffer(raw,"<f4",V*3,116952).reshape(-1,3).astype(float)
T=np.frombuffer(raw,"<f4",V*2,233904).reshape(-1,2).astype(float); F=np.frombuffer(raw,"<u2",52368,311872).reshape(-1,3)
img=np.asarray(Image.open(sys.argv[2]).convert("RGB")).astype(float)/127.5-1; H,W,_=img.shape
rng=np.random.default_rng(5); a,b,c=P[F[:,0]],P[F[:,1]],P[F[:,2]]
area=np.linalg.norm(np.cross(b-a,c-a),axis=1)
def tangent():
    e1,e2=b-a,c-a; d1,d2=T[F[:,1]]-T[F[:,0]],T[F[:,2]]-T[F[:,0]]; r=d1[:,0]*d2[:,1]-d2[:,0]*d1[:,1]; r=np.where(np.abs(r)<1e-12,1e-12,r)
    return (e1*d2[:,1:2]-e2*d1[:,1:2])/r[:,None],-(e2*d1[:,:1]-e1*d2[:,:1])/r[:,None]
tan,bit=tangent()
M=900000; f=rng.choice(len(F),M,p=area/area.sum()); u,v=rng.random(M),rng.random(M); s=u+v>1; u[s],v[s]=1-u[s],1-v[s]; w=1-u-v
mix=lambda A:A[F[f,0]]*w[:,None]+A[F[f,1]]*u[:,None]+A[F[f,2]]*v[:,None]
p,n,t=mix(P),mix(N),mix(T); n/=np.linalg.norm(n,axis=1)[:,None]
def look(im): return np.stack([map_coordinates(im[...,k],[(t[:,1]%1)*(H-1),(t[:,0]%1)*(W-1)],order=1) for k in range(3)],1)
m=look(img); tt=tan[f]-n*(tan[f]*n).sum(1)[:,None]; tt/=np.linalg.norm(tt,axis=1)[:,None]+1e-9; bb=np.cross(n,tt); bb*=np.sign((bb*bit[f]).sum(1))[:,None]
q=tt*m[:,:1]+bb*m[:,1:2]+n*m[:,2:3]; q/=np.linalg.norm(q,axis=1)[:,None]
# Detail: how quickly the true surface direction turns around a point.
from scipy.spatial import cKDTree
tree=cKDTree(p); _,i=tree.query(p,k=24,workers=-1); near=q[i].mean(1); edge=1-np.linalg.norm(near,axis=1)
hollow=((p[i].mean(1)-p)*n).sum(1)
np.savez(sys.argv[3]+".npz",p=p.astype("f4"),n=q.astype("f4"),e=edge.astype("f4"),h=hollow.astype("f4"))
print(p.min(0),p.max(0),np.percentile(edge,[10,50,80,90,97,99]),np.percentile(hollow,[1,10,50,90,99]))
