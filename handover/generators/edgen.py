# edgen.py <seed> <n> <out>: near beside late signals, with rule edits of either promise, hand moves, counts, chains of three and signals told in time
import random,json,sys
src=open(sys.path[0]+"/sgen.py").read().split("k,seed,n,o=")[0]; exec(src)
def ms(o): return (o.get("days",0)*1440+o.get("hours",0)*60+o.get("minutes",0))*M
seed,n,o=int(sys.argv[1]),int(sys.argv[2]),sys.argv[3]; res=[]
for i in range(seed*1000000,seed*1000000+n):
    r=random.Random(i); e=f"q{i}x"; far=T(45,9)
    Pd=r.choice([6,13,20,5,10,18]); P=T(Pd); out=[{"weekdays":[day(P+D)]}]
    po=r.choice([0,60,60,120]); c=P+r.randrange(7*60,20*60)*M; np=r.choice([2,2,3])
    p={"rules":[{"on":{"event":e,"offset":dur(po),"each":True},"start":S0},{"at":[W(c),W(far)]}],**Z}
    if r.random()<.25: p["rules"][0]["count"]=r.randrange(2,6)
    if r.random()<.15: p["shift"]="after"
    pr=[p]
    for k in range(1,np):
        qo=r.choice([24*60,24*60,24*60,20*60,10,60,-60,48*60]) if k==1 else r.choice([24*60,60,10,-60])
        q={"rules":[{"near":{"of":{"memory":k-1},"offset":dur(qo) if qo>=0 else {"hours":-1}}},{"at":[W(far)]}],**Z}
        if r.random()<.85: q["except"]=out
        if r.random()<.35: q["rules"][0]["count"]=r.randrange(1,5)
        if r.random()<.3: q["rules"].append({"at":[W(P+r.randrange(-24,96)*H+r.choice([0,0,10,30])*M)]})
        if r.random()<.15: q["shift"]=r.choice(["after","before"])
        pr.append(q)
    ops=[]; late=[]
    for m in range(r.choice([1,1,2,3])):
        told=(c+r.randrange(1,8*60)*M)//1000*1000; hap=min(c-M,told)-r.randrange(1,26*60)*M
        if late and r.random()<.3: told=late[0][0]+r.choice([0,0,600000])
        if late and r.random()<.3: hap=late[0][1]
        late.append((told,hap)); ops.append({"t":told,"op":"signal","id":f"{e}s{m}","event":e,"happened":min(hap,told)})
    for m in range(r.choice([0,1,2,3])):
        t=P+r.randrange(-40*60,120*60)*M; ops.append({"t":t,"op":"signal","id":f"{e}i{m}","event":e,"happened":t})
    def rule_edit(on,t):
        q=pr[on]; last=len(q["rules"])
        k=r.choice(["add","add","front","drop","until","count","offset"])
        clock=lambda:{"at":[W(P+r.randrange(4,20)*D+r.randrange(0,24)*H)]}
        if k=="add": pa=[[["rules",last],clock()]]
        elif k=="front": pa=[[["rules",0],clock()]]
        elif k=="drop" and last>2: pa=[[["rules",last-1],None]]
        elif k=="until": pa=[[["rules",0,"until"],W(P+r.randrange(8,20)*D)]]
        elif k=="count": pa=[[["rules",0,"count"],r.choice([None,1,2,3])]]
        elif k=="offset" and on==0: pa=[[["rules",0,"on","offset"],dur(r.choice([0,30,120,180]))]]
        elif k=="offset": pa=[[["rules",0,"near","offset"],dur(r.choice([60,20*60,26*60]))]]
        else: pa=[[["rules",last],clock()]]
        if pa[0][1] is None and pa[0][0][-1]=="count" and "count" not in q["rules"][0]: pa=[[["rules",0,"count"],2]]
        return {"t":t,"on":on,"op":"edit","patch":pa}
    x=late[0]; own=x[1]+ms(dur(po)); t0=x[0]; edited=set()
    for on in range(1,np): 
        off=pr[on]["rules"][0]["near"]["offset"]; own+=ms(off)
        if own>t0+M and r.random()<.45:
            a=t0+r.randrange(1,max(2,(own-t0)//M))*M; b=(own+r.randrange(-60,96*60)*M)//M*M
            ops.append({"t":a+3000,"on":on,"op":"move","turn":own,"to":max(b,a+5*M)})
    for _ in range(r.choice([1,1,2,2,3])):
        t=t0+int(r.random()**1.5*60*H)//1000*1000+7000; on=r.randrange(np); k=r.random()
        if k<.7 and on not in edited: edited.add(on); ops.append(rule_edit(on,t))
        elif k<.8: ops.append({"t":t,"on":on,"op":"edit","patch":[[["except"],None]]})
        elif k<.87: ops.append({"t":t,"on":on,"op":"pause","until":(t+r.randrange(1,30)*H)//M*M})
        elif k<.93: ops.append({"t":t,"on":on,"op":"word"})
        else: ops+=[{"t":t,"on":on,"op":"status","to":"invalidated"},{"t":t+r.randrange(1,20*60)*M,"on":on,"op":"restore"}]
    ops.sort(key=lambda o:o["t"]); ops.append({"t":T(52),"op":"ring"})
    res.append({"id":i,"start":T(2),"kind":f"ed{np}","promises":pr,"ops":ops})
open(o,"w").write("".join(json.dumps(h)+"\n" for h in res))
