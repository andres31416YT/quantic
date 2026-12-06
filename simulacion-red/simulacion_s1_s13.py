"""Simulación de los parámetros S1, S7 y S9 que se fijaron el 5-dic-2026.

S1: suministro e inflación de la emisión. S9: tarifa base con tres objetivos
(límite/2, 4 MB fijo, 4/5 del máximo) frente a demanda real. S7: recuperación
de ASERT con vida media de 0,5, 1 y 2 días si la potencia cae a 50 % o 10 %.
Solo imprime. Salida guardada en resultados/s1_s13.txt.
"""
import math, random
COIN=10**8
# ---------- S1 emisión ----------
H=1_051_200; init=6*COIN; tail=3*COIN//10
def sub(h):
    k=h//H; s=0 if k>=64 else init>>k; return max(s,tail)
sup=0; out={}
for y in range(1,101):
    sup+=sum(sub(h) for h in [ (y-1)*262800 ])*262800  # subsidy constant within year? halving every 4 yrs exactly aligned
    if y in (4,8,12,16,20,24,30,40,50,100): out[y]=sup/COIN
print("supply",out)
k=next(k for k in range(64) if (init>>k)<=tail); print("tail starts halving",k,"year",4*k)
print("inflation y21", 262800*tail/COIN/out[20]*100, "y50", 262800*tail/COIN/out[50]*100)
print("years to 30M",(30e6-out[20])/(262800*0.3)+20)
# ---------- S9: bucle base fee / límite adaptativo ----------
def run(rule, demand_mb, days=30, seed=1):
    # demanda: a tarifa base mínima la gente quiere demand_mb/bloque; elasticidad: q = D*exp(-(b-1)/50)
    sizes=[4.0]*720; b=1.0; res=[]
    for i in range(days*720):
        m=sorted(sizes[-720:])[360]
        L=min(max(1.25*m,4),8); P=min(max(m,4),8)
        tgt={'L/2':L/2,'4MB fijo':4.0,'max/1.25':8/1.25}[rule]
        want=demand_mb*math.exp(-(b-1)/50)
        # minero llena hasta P sin penalización; por encima solo si propinas cubren (asumimos propina pequeña → se queda en P si want>P, crece 2 % sobre P)
        used=min(want, max(P, min(L, P*1.02)) if want>P else want)
        sizes.append(used)
        b=max(1.0, b*(1+(used-tgt)/tgt/8)) if used<=tgt else b+max(b*(used-tgt)/tgt/8,1)
        res.append((L,used,b))
    L,used,b=res[-1]; return round(L,2),round(used,2),round(b,1)
for d in (3,6,10):
    for r in ('L/2','4MB fijo','max/1.25'):
        print("S9 demanda",d,"MB",r,"-> L,usado,tarifa base(quanta/vB)",run(r,d))
# ---------- S7: ASERT ----------
def asert(hl, shock, n=20000, seed=7):
    rnd=random.Random(seed); T=120; t=0; target=1.0; hr=1.0; anchor_t=0; anchor_h=0; times=[]
    for h in range(1,n):
        if h==5000: hr=shock
        if h==12000: hr=1.0
        diff=1/target; dt=rnd.expovariate(hr/diff)*T
        t+=dt; times.append((h,dt))
        target=2**((t-h*T)/hl)  # ASERT idealizado anclado en génesis
    # métricas: bloques lentos tras el shock
    after=[dt for h,dt in times if 5000<=h<5200]
    rec=next((h-5000 for h in range(5000,12000) if sum(dt for hh,dt in times[h-1:h+29])/30<180),None)
    back=[dt for h,dt in times if 12000<=h<12200]
    allstd=(sum((dt-T)**2 for h,dt in times[1000:4999])/3999)**.5
    return dict(primeras200_media_min=round(sum(after)/len(after)/60,1), bloques_hasta_recuperar=rec, horas_recuperar=round(sum(dt for h,dt in times if 5000<=h<5000+(rec or 0))/3600,1), std_normal_s=round(allstd), tras_volver_media_s=round(sum(back)/200))
for hl in (0.5,1,2):
    for sh in (0.5,0.1):
        print("S7 hl",hl,"días, hashrate x",sh, asert(hl*86400, sh))
