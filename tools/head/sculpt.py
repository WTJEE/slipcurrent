"""Sculpts a classical head out of simple shapes and scatters points evenly over it."""
import numpy as np, sys
from scipy.ndimage import map_coordinates, gaussian_filter, laplace
from PIL import Image
N=int(sys.argv[2]) if len(sys.argv)>2 else 230
lo=np.array([-1.05,-1.62,-1.25]); hi=np.array([1.05,1.32,1.25]); st=(hi[1]-lo[1])/N
dim=np.ceil((hi-lo)/st).astype(int)
X,Y,Z=np.meshgrid(*[lo[i]+np.arange(dim[i])*st for i in range(3)],indexing="ij",sparse=False)
X=X.astype("f4");Y=Y.astype("f4");Z=Z.astype("f4"); A=np.abs(X)
def ell(c,r,x=A):
    a,b,d=(x-c[0])/r[0],(Y-c[1])/r[1],(Z-c[2])/r[2]; k=np.sqrt(a*a+b*b+d*d)+1e-6
    g=np.sqrt((a/r[0])**2+(b/r[1])**2+(d/r[2])**2)+1e-6
    return k*(k-1)/g
def cone(a,b,ra,rb,x=A):
    a,b=np.array(a),np.array(b); v=b-a
    t=np.clip(((x-a[0])*v[0]+(Y-a[1])*v[1]+(Z-a[2])*v[2])/(v@v),0,1)
    return np.sqrt((x-a[0]-v[0]*t)**2+(Y-a[1]-v[1]*t)**2+(Z-a[2]-v[2]*t)**2)-(ra+(rb-ra)*t)
def u(a,b,k):
    h=np.clip(.5+.5*(b-a)/k,0,1); return b+(a-b)*h-k*h*(1-h)
def s(a,b,k): return -u(-a,b,k)
# skull and face
d=ell((0,.30,-.12),(.655,.68,.83))
d=u(d,ell((0,-.20,.13),(.545,.72,.60)),.16)
d=u(d,ell((0,-.60,.20),(.43,.36,.45)),.14)
d=u(d,cone((.44,-.42,.04),(.10,-.84,.47),.10,.10),.16)      # jaw line
d=u(d,ell((0,-.850,.545),(.165,.120,.120)),.14)              # chin
d=u(d,ell((.35,-.20,.50),(.17,.13,.15)),.16)                # cheekbones
d=u(d,ell((0,.36,.50),(.42,.26,.25)),.16)                   # forehead
# eyes
d=s(d,ell((.235,-.015,.79),(.165,.100,.15)),.09)
d=u(d,cone((.085,.105,.745),(.27,.150,.700),.046,.040),.05)  # brows
d=u(d,cone((.27,.150,.700),(.43,.075,.545),.040,.030),.05)
ball=ell((.232,-.030,.585),(.132,.105,.122)); d=u(d,ball,.015)
lid=ell((.232,-.026,.588),(.146,.115,.134)); open_=ell((.232,-.036,.72),(.116,.046,.14))
d=u(d,s(lid,open_,.008),.012)
# nose
d=u(d,cone((0,.09,.700),(0,-.290,.890),.050,.058),.06)
d=u(d,ell((0,-.322,.885),(.066,.056,.066)),.04)
d=u(d,ell((.080,-.350,.805),(.050,.050,.075)),.035)
d=s(d,ell((.044,-.398,.835),(.024,.030,.040)),.02)
# mouth
d=s(d,ell((0,-.455,.805),(.022,.055,.03)),.03)
d=u(d,ell((0,-.60,.60),(.24,.15,.17)),.12)
d=u(d,cone((0,-.553,.775),(.175,-.592,.665),.040,.014),.018)
d=u(d,cone((0,-.640,.760),(.150,-.612,.675),.050,.016),.022)
d=s(d,cone((0,-.594,.820),(.195,-.598,.680),.016,.012),.010)
d=s(d,ell((0,-.735,.755),(.13,.035,.06)),.07)
# ears
ca,sa=np.cos(.35),np.sin(.35); xx=A-.655; zz=Z+.10; ex=xx*ca+zz*sa; ez=-xx*sa+zz*ca; ey=Y+.10
rim=np.sqrt((np.sqrt((ey/.20)**2+(ez/.125)**2)-1)**2*.0225+ex**2)-.030
lobe=np.sqrt((ey+.19)**2+(ez-.05)**2*1.2+ex**2)-.055
bowl=np.sqrt((ey/.19)**2+(ez/.115)**2+(ex/.03)**2)*.03-.03
inner=np.sqrt((np.sqrt(((ey-.02)/.115)**2+((ez-.015)/.065)**2)-1)**2*.008+ex**2)-.018
d=u(d,u(u(u(rim,lobe,.04),bowl,.02),inner,.015),.03)
# neck, cut as a bust
d=u(d,cone((0,-.55,-.16),(0,-1.9,-.24),.385,.43),.14)
d=u(d,cone((.42,-.45,-.20),(.12,-1.55,.22),.075,.085),.09)
d=u(d,ell((0,-1.13,.17),(.06,.09,.07)),.09)
d=np.maximum(d,-(Y+1.42+.10*Z))
# curls
rng=np.random.default_rng(11); seeds=[]
gold=np.pi*(3-5**.5)
for i in range(190):
    y=1-2*(i+.5)/190; r=(1-y*y)**.5; p=np.array([r*np.cos(i*gold),y,r*np.sin(i*gold)])+rng.normal(0,.035,3); p/=np.linalg.norm(p)
    q=np.array([0,.30,-.13])+p*np.array([.735,.80,.915])
    line=.50-.34*max(0,(abs(q[0])-.30)/.36)   # hairline over the forehead, lower at the temples
    front=q[2]>.10
    if front and q[1]<line+.10: continue
    if not front and q[1]<(-.42 if q[2]<-.30 else .10-.9*max(0,-q[2]-.02)): continue
    seeds.append((q,p,rng.uniform(.15,.225),rng.uniform(0,6.28),rng.choice([-1,1])))
hair=ell((0,.31,-.13),(.685,.735,.865)); hair=np.maximum(hair,-(Y-(.47-.95*np.clip(A-.28,0,.5)+np.where(Z<.1,-1.6*np.clip(.1-Z,0,.5),0))))
for q,p,r,a,w in seeds:
    lohi=[slice(max(0,int((q[j]-1.7*r-lo[j])/st)),int((q[j]+1.7*r-lo[j])/st)+2) for j in range(3)]; b=tuple(lohi)
    v=np.stack([X[b]-q[0],Y[b]-q[1],Z[b]-q[2]],-1); h=v@p; t1=np.cross(p,[.3,.9,.2]); t1/=np.linalg.norm(t1); t2=np.cross(p,t1)
    e,f=v@t1,v@t2*1.12; rr=np.sqrt(e*e+f*f); ang=np.arctan2(f,e)*w+a
    turn=np.cos(ang-rr/r*7.0)                      # a lock winding towards its middle
    body=np.sqrt(rr**2+(h*1.25)**2)-r*(.94+.20*turn*np.clip(rr/r*2.5,0,1))
    hair[b]=u(hair[b],body*.8,.018)
d=u(d,hair,.02)
d=gaussian_filter(d,.55)
curv=gaussian_filter(laplace(d),.7)/st
g=np.stack(np.gradient(d,st),0)
# Random lines meet a surface evenly over its area.
def lines(n,rng):
    c=(lo+hi)/2; R=np.linalg.norm(hi-lo)/2
    v=rng.normal(size=(n,3)); v/=np.linalg.norm(v,axis=1)[:,None]
    a=np.cross(v,rng.normal(size=(n,3))); a/=np.linalg.norm(a,axis=1)[:,None]; b=np.cross(v,a)
    r=R*np.sqrt(rng.random(n)); t=rng.random(n)*2*np.pi
    o=c+a*(r*np.cos(t))[:,None]+b*(r*np.sin(t))[:,None]; T=np.arange(-R,R,st*.8)
    P=o[:,None]+v[:,None]*T[None,:,None]; I=((P-lo)/st).reshape(-1,3).T
    f=map_coordinates(d,I,order=1,mode="constant",cval=1).reshape(n,-1)
    i,j=np.nonzero((f[:,:-1]>0)!=(f[:,1:]>0)); k=f[i,j]/(f[i,j]-f[i,j+1]); return P[i,j]+(P[i,j+1]-P[i,j])*k[:,None]
pts=[]; want=170000
while sum(map(len,pts))<want: pts.append(lines(6000,rng))
p=np.concatenate(pts); I=((p-lo)/st).T
n=np.stack([map_coordinates(g[i],I,order=1) for i in range(3)],1); n/=np.linalg.norm(n,axis=1)[:,None]+1e-6
c=map_coordinates(curv,I,order=1)
np.savez(sys.argv[1],p=p.astype("f4"),n=n.astype("f4"),c=c.astype("f4")); print(len(p),np.percentile(c,[2,10,50,90,98]))
