# sgen.py <kind near|day> <seed> <n> <out>
import json,random,sys
from rgen import T,W,H,M,D,day
S0="2020-01-01T00:00"; Z={"zone":"Asia/Seoul","country":"KR"}
def dur(m): return {"minutes":m} if m%60 else {"hours":m//60} if m else {}
def edits(h,r,n,t0,out,np):
    k=r.choice(["skip","word","pause","except","noex","merge","move","close+restore","word"])
    ops=h["ops"]; on=r.choice([np-1,np-1,0]) if np>1 else 0; t=t0//1000*1000+7
    o={"t":t,"on":on}
    if k=="skip": o.update(op="skip",turn=T(45,9))
    elif k in("word","merge"): o["op"]=k
    elif k=="pause": o.update(op="pause",until=(t+r.randrange(1,40)*H)//M*M)
    elif k=="except": o.update(op="edit",patch=[[["except"],r.choice([out,out+[{"weekdays":[day(t)]}]])]])
    elif k=="noex": o.update(op="edit",patch=[[["except"],None]])
    elif k=="move": o.update(op="edit",patch=[[["also"],[W(T(44,10))]]])
    else:
        ops.append(dict(o,op="status",to="invalidated")); o=dict(o,t=t+r.randrange(1,20*60)*M,op="restore")
    ops.append(o)
def near(i,r):
    e=f"y{i}x"; P=T(r.choice([6,13,20,5,10,18])); out=[{"weekdays":[day(P+D)]}]; mid=P+D
    n=r.choice([2,2,2,3]); far=T(45,9); c=P+r.randrange(12*60,21*60)*M
    po=r.choice([0,10,60,60,90,180]); pr=[]
    on={"event":e,"offset":dur(po),"each":True}
    if r.random()<.15: del on["each"]
    ru={"on":on,"start":S0}
    p={"rules":[ru,{"at":[W(c),W(far)]}],**Z}
    if r.random()<.2: ru["count"]=r.randrange(1,4)
    if r.random()<.25: p["shift"]=r.choice(["after","before"])
    if r.random()<.15: p["except"]=out
    pr.append(p)
    for k in range(1,n):
        qo=r.choice([0,10,60,60,120,180,300,1560])
        rules=[{"near":{"of":{"memory":k-1},"offset":dur(qo)}},{"at":[W(far)]}]
        if r.random()<.15: rules[0]["count"]=r.randrange(1,5)
        if r.random()<.1: rules[0]["until"]=W(mid+r.randrange(-6*60,24*60)*M)
        if r.random()<.35: rules.append({"on":{"event":e+"d","each":True,"offset":dur(r.choice([0,60,180]))},"start":S0})
        if r.random()<.2: rules.append({"at":[W(P+r.randrange(18*60,40*60)*M)]})
        q={"rules":rules,"except":out,**Z}
        if r.random()<.45: q["shift"]=r.choice(["after","after","before"])
        pr.append(q)
    ops=[]; m=0
    for _ in range(r.choice([1,1,2,2,3])):
        told=mid-r.randrange(-30,5*60)*M; hap=min(c-1*M,told)-r.randrange(0,180)*M
        if r.random()<.4: hap=told-r.randrange(0,300)*M
        ops.append({"t":told//1000*1000+r.randrange(60)*1000,"op":"signal","id":f"{e}s{m}","event":e,"happened":hap}); m+=1
    if r.random()<.5:
        for _ in range(r.choice([1,2])):
            hap=mid-r.randrange(0,240)*M; told=max(hap,mid+r.randrange(-60,900)*M)
            ops.append({"t":told+r.randrange(60)*1000,"op":"signal","id":f"{e}s{m}","event":e+"d","happened":hap}); m+=1
    h={"id":i,"start":T(2),"kind":f"n{n}","promises":pr,"ops":ops}
    f=min(o["t"] for o in ops)
    for _ in range(r.choice([0,0,1,1,2])): edits(h,r,n,f+int(r.random()**2*30*H),out,n)
    ops.sort(key=lambda o:o["t"]); ops.append({"t":T(52),"op":"ring"}); return h
def days(i,r):
    e=f"x{i}x"; ex=r.sample(range(7),r.choice([1,1,2])); names=['monday','tuesday','wednesday','thursday','friday','saturday','sunday']
    out=[{"weekdays":[names[d] for d in ex]}]; far=T(45,9); base=T(r.randrange(3,12)); off=r.choice([5,20,24,26,26,30,48,50])*60
    on={"event":e,"offset":dur(off),"each":True}; ru={"on":on,"start":S0}
    clocks=sorted({base+r.randrange(0,48*60)*M for _ in range(r.choice([1,1,2]))})
    p={"rules":[ru,{"at":[W(c) for c in clocks]+[W(far)]}],"except":out,**Z}
    if r.random()<.45: p["shift"]=r.choice(["after","after","before"])
    if r.random()<.2: ru["count"]=r.randrange(1,5)
    if r.random()<.1: del on["each"]; ru.pop("count",None)
    if r.random()<.1: ru["until"]=W(base+r.randrange(24,150)*H)
    if r.random()<.2: p["rules"].append({"on":{"event":e+"d","each":True,"offset":dur(r.choice([0,5,26])*60)},"start":S0})
    if r.random()<.04: p["unless"]=[{"event":e+"d"}]
    pr=[p]
    if r.random()<.35:
        q={"rules":[{"near":{"of":{"memory":0},"offset":dur(r.choice([0,60,300]))}},{"at":[W(far)]}],**Z}
        if r.random()<.6: q["except"]=out
        if r.random()<.4: q["shift"]="after"
        pr.append(q)
    ops=[]; t=clocks[0]-r.randrange(0,300)*M
    for m in range(r.choice([2,3,3,4,5])):
        told=t+r.choice([0,r.randrange(1,30*60),r.randrange(6*60,30*60),r.randrange(6*60,30*60)])*M
        ops.append({"t":told+r.randrange(60)*1000,"op":"signal","id":f"{e}s{m}","event":e if r.random()<.85 else e+"d","happened":t}); t+=r.randrange(1,60*60)*M
    h={"id":i,"start":T(2),"kind":"days","promises":pr,"ops":ops}
    for _ in range(r.choice([0,0,1,1,2])): edits(h,r,len(pr),r.choice(ops)["t"]+int(r.random()**2*40*H),out,len(pr))
    ops.sort(key=lambda o:o["t"]); ops.append({"t":T(52),"op":"ring"}); return h
k,seed,n,o=sys.argv[1],int(sys.argv[2]),int(sys.argv[3]),sys.argv[4]
open(o,'w').write("".join(json.dumps((near if k=='near' else days)(seed*1000000+i,random.Random(seed*1000000+i)))+"\n" for i in range(n)))
