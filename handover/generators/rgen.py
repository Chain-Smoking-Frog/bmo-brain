# A reader's own histories: rgen.py <seed> <n> <out>. Times are Seoul's, in January and February 2090.
import random,json,datetime,sys
M=60000;H=60*M;D=24*H
KST=datetime.timezone(datetime.timedelta(hours=9))
def T(d,h=0,m=0,s=0): return int(datetime.datetime(2090,1,1,tzinfo=KST).timestamp()*1000)+((d-1)*24+h)*H+m*M+s*1000
def dt(t): return datetime.datetime.fromtimestamp(t/1000,KST)
def W(t): return dt(t).strftime('%Y-%m-%dT%H:%M:%S')
def date(t): return dt(t).strftime('%Y-%m-%d')
DAYS=['monday','tuesday','wednesday','thursday','friday','saturday','sunday']
def day(t): return DAYS[dt(t).weekday()]
HOL={'2090-01-01','2090-01-29','2090-01-30','2090-01-31','2090-02-01'}
def mins(o): return o.get("days",0)*1440+o.get("hours",0)*60+o.get("minutes",0)
def out_of(ex,t):
    d=day(t);o=date(t);off=d in DAYS[5:] or o in HOL
    for s in ex:
        ok=True
        if "weekdays" in s: ok&=d in s["weekdays"]
        if "dates" in s: ok&=o in s["dates"]
        if "range" in s: ok&=s["range"]["from"]<=o<=s["range"]["to"]
        if "holiday" in s: ok&=o in HOL
        if "kinds" in s: ok&=any({"off":off,"workday":not off,"weekend":d in DAYS[5:],"weekday":d not in DAYS[5:]}[k] for k in s["kinds"])
        if ok: return True
    return False
def off(r): return r.choices([{},{"minutes":r.choice([1,10,90])},{"hours":1},{"hours":r.randrange(2,30)},{"days":r.choice([1,2,3])},{"hours":-r.randrange(1,5)}],[3,2,4,3,2,.3])[0]
def excepts(r,P):
    N=P+D
    k=r.random()
    if k<.45: return [{"weekdays":r.sample(DAYS,r.choice([1,2]))}] if r.random()<.25 else [{"weekdays":[day(N)]}]
    if k<.6: return [{"dates":[date(N)]}]
    if k<.7: return [{"range":{"from":date(N),"to":date(N+r.randrange(0,3)*D)}}]
    if k<.85: return [{"kinds":["off"]}]
    if k<.95: return [{"holiday":[]}]
    return [{"weekdays":[day(N)]},{"dates":[date(N+r.randrange(1,4)*D)]}]
def hist(i,r):
    e=f"r{i}"
    # P the day the turns stand on, the next one excluded: before a weekend, before the new year's holidays, or any.
    Pd=r.choice([6,13,20,r.randrange(5,24),28,27,26]); P=T(Pd)
    for _ in range(30):
        ex=excepts(r,P)
        if out_of(ex,P+D+H) and (r.random()<.12 or not out_of(ex,P+H)): break
    if r.random()<.1: ex=[]
    kind=r.choices(['each','once','all'],[52,24,24])[0]
    o=off(r);O=mins(o)*M
    on={"offset":o}
    evs=[e]
    if kind=='all':
        evs=[e,e+"b"]+([e+"d"] if r.random()<.2 else [])
        on["all"]=[{"event":x} for x in evs]
    else:
        on["event"]=e
        if kind=='each': on["each"]=True
    rule={"on":on,"start":"2020-01-01T00:00" if r.random()<.8 else W(T(3))}
    if kind=='each' and r.random()<.4: rule["count"]=r.randrange(1,5)
    if kind!='each' and r.random()<.05: rule["count"]=r.randrange(1,3)
    if r.random()<(.25 if kind!='each' else .08): on["by"]=W(P+r.randrange(0,5*24*60)*M)
    if r.random()<.08: rule["until"]=W(P+r.randrange(12*60,4*24*60)*M)
    c=P+r.randrange(15*60,23*60)*M                    # what is read last before the overtaking ring
    if r.random()<.4: c-=r.randrange(1,7)*D               # or some days before it
    rules=[rule]
    clock=r.random()<.75
    clocks=[c] if clock else []
    if r.random()<.35: clocks+=[P+r.randrange(0,5*24*60)*M for _ in range(r.randrange(1,3))]
    far=T(45,9)
    if r.random()<.6: clocks.append(far)
    if clocks: rules.append({"at":[W(x) for x in sorted(set(clocks))]})
    two=r.random()<(.75 if kind!='each' else .25)
    if two: rules.append({"on":{"event":e+"c" if r.random()<.85 else e,"each":r.random()<.9,"offset":off(r)},"start":"2020-01-01T00:00"})
    q=r.random()
    if q<.06: rules.append({"every":{"n":r.randrange(5,40),"unit":"hour"},"start":W(P+r.randrange(0,48)*H)})
    elif q<.12: rules.append({"every":{"unit":"day","times":[{"at":"%02d:30:00"%r.randrange(24)}]},"start":W(P+r.randrange(0,48)*H)})
    elif q<.15: rules.append({"every":{"n":r.randrange(1,3),"unit":"day","from":"done","times":[{"at":"09:00:00"}]},"start":W(P)})
    src=None
    if r.random()<.08:
        src={"rules":[{"on":{"event":e,"each":True,"offset":off(r)},"start":"2020-01-01T00:00"},{"at":[W(c)]}],"zone":"Asia/Seoul","country":"KR","except":ex}
        rules.append({"near":{"of":{"memory":0},"offset":r.choice([{},{"hours":2},{"hours":-2}])}})
    if r.random()<.3: r.shuffle(rules)
    s={"rules":rules,"zone":"Asia/Seoul","country":"KR"}
    if ex: s["except"]=ex
    sh=r.choice([None,'after','after','before'])
    if sh: s["shift"]=sh
    if r.random()<.15: s["also"]=[W(P+r.randrange(16*60,72*60)*M) for _ in range(r.choice([1,1,2]))]
    if r.random()<.12: s["unless"]=[{"event":e+"u"}]
    if r.random()<.04: s["paused"]={"until":W(P+r.randrange(20,70)*H)}
    ops=[];n=0
    def sig(ev,h,t):
        nonlocal n
        ops.append({"t":max(t,h)//1000*1000,"op":"signal","id":f"s{n}","event":ev,"happened":h}); n+=1
    if not clock: ops.append({"t":c,"op":"word"})
    # The one that rings late in the evening, and those whose turns it takes the reading past.
    a=r.randrange(max(c+M,P+15*H),P+D-M) if r.random()<.92 else c+r.randrange(1,30*60)*M
    over=[x["on"]["event"] for x in rules if x.get("on") and x["on"].get("each")] or [e]
    aev=r.choice(over); ao=next((mins(x["on"]["offset"])*M for x in rules if x.get("on") and x["on"].get("event")==aev),0)
    sig(aev,min(c-r.randrange(1,120)*M-ao,a-M),a+r.randrange(60)*1000)
    for k in range(r.choice([1,1,2,2,3])):
        ev=r.choice(evs) if r.random()<.85 else e+"c"
        turn=r.randrange(min(c,a)-30*M,a+30*M)//M*M if r.random()<.8 else P+r.randrange(-24*60,60*60)*M
        h=turn-O
        told=P+D+r.randrange(-30,24*60)*M if r.random()<.75 else h+r.randrange(0,40)*1000
        sig(ev,h,told+r.randrange(60)*1000)
    if kind=='all' and r.random()<.8:
        for ev in evs:
            if not any(x.get("event")==ev for x in ops):
                turn=r.randrange(min(c,a)-6*H,a+2*H)//M*M if r.random()<.7 else P+r.randrange(-48*60,96*60)*M
                h=turn-O; sig(ev,h,h+r.randrange(0,40)*1000 if r.random()<.6 else P+D+r.randrange(-60,48*60)*M)
    for _ in range(r.choice([0,0,1,2])):
        h=P+r.randrange(-12*60,96*60)*M; sig(r.choice(evs+[e,e+"u"]),h,h+(r.randrange(0,40)*1000 if r.random()<.5 else r.randrange(5,30*60)*M))
    last=sorted(x["t"] for x in ops)[min(1,len(ops)-1)]
    onat=rules.index(rule); t=last
    for _ in range(r.choice([0,1,1,2,2,3])):
        t=t+int(r.random()**2*40*H)//1000*1000+7
        k=r.choices(["skip","move","word","pause","endless","resume","except","noexcept","shift","offset","rotate","also","count","by","drop","add","unless","start","until","done"],
                    [3,1,2,3,3,1,3,1.5,1.5,2,1,1,1,.7,.7,1,.4,.4,.5,.5])[0]
        R=["rules",onat]
        op={"t":t,"op":"edit"}
        if k in("skip","move"):
            op["op"]=k; op["turn"]=r.choice(clocks or [far])
            if k=="move": op["to"]=(t+r.randrange(1,60)*H)//M*M
        elif k in("word","resume","done"): op["op"]=k
        elif k=="pause":
            op["op"]=k; op["until"]=(t+r.randrange(1,60)*H)//M*M
            if r.random()<.4: ops.append({"t":t+r.randrange(1,30)*H,"op":"resume"})
        elif k=="endless":
            op["op"]="pause"; ops.append({"t":t+r.randrange(1,60)*H+3,"op":"resume"})
        elif k=="except": op["patch"]=[[["except"],r.choice([excepts(r,P),excepts(r,P-D),[{"weekdays":r.sample(DAYS,2)}]])]]
        elif k=="noexcept": op["patch"]=[[["except"],None]]
        elif k=="shift": op["patch"]=[[["shift"],r.choice(["after","before",None])]]
        elif k=="offset": op["patch"]=[[R+["on","offset"],off(r)]]
        elif k=="rotate": op["patch"]=[[["rules",0],{"at":[W(far+H)]}]]; onat+=1
        elif k=="also": op["patch"]=[[["also"],[W((t+r.randrange(1,60)*H)//M*M)]]]
        elif k=="count": op["patch"]=[[R+["count"],r.choice([None,1,2,3,5])]]
        elif k=="by": op["patch"]=[[R+["on","by"],r.choice([None,W((t+r.randrange(-20,60)*H)//M*M)])]]
        elif k=="drop":
            if len(rules)<2 or onat==len(rules)-1: continue
            op["patch"]=[[["rules",len(rules)-1],None]]; rules=rules[:-1]
            if any(z.get("op")=="edit" for z in ops): op["op"]="word"; del op["patch"]
        elif k=="add": op["patch"]=[[["rules",onat+1],{"on":{"event":r.choice(evs),"each":True,"offset":off(r)},"start":"2020-01-01T00:00"}]]
        elif k=="unless": op["patch"]=[[["unless"],[{"event":e+"u"}]]]
        elif k=="start": op["patch"]=[[R+["start"],W(P+r.randrange(-24,30)*H)]]
        elif k=="until": op["patch"]=[[R+["until"],W(P+r.randrange(10,90)*H)]]
        ops.append(op)
    ops.sort(key=lambda x:x["t"])
    if r.random()<.08:
        z=r.randrange(len(ops))
        for x in ops[z:z+2]: x["away"]=True
    ops.append({"t":T(52),"op":"ring"})
    h={"id":i,"start":T(2),"kind":kind,"schedule":s,"ops":ops}
    if src: h["source"]=src
    return h
if __name__=='__main__':
    seed,n,out=int(sys.argv[1]),int(sys.argv[2]),sys.argv[3]
    with open(out,'w') as f:
        for i in range(n): f.write(json.dumps(hist(seed*1000000+i,random.Random(seed*1000000+i)))+"\n")
