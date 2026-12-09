import json,sys,statistics as st,datetime as dt
D=lambda s:dt.datetime.fromisoformat(s.replace('Z','+00:00'))
d=sys.argv[1]
gh={p['id']:p for p in json.load(open(d+'/prs.json'))}
rows=json.load(open(d+'/sessions.json'))
groups=json.load(open(d+'/groups.json'))
rows=[r for r in rows if r['id'] not in groups['exclude']]
shared_map=groups['shared']
big=groups['big_shared']
def summarize(name,sessions,prmap):
  prs=sorted({p for s in sessions for p in prmap(s)})
  cost=sum(s['cost'] for s in sessions); tok=sum(s['in']+s['out']+s['cr']+s['cw'] for s in sessions)
  out=sum(s['out'] for s in sessions); cr=sum(s['cr'] for s in sessions); cw=sum(s['cw'] for s in sessions); inn=sum(s['in'] for s in sessions)
  merged=[p for p in prs if gh[p]['m']]
  ttm=[(D(gh[p]['m'])-D(gh[p]['c'])).total_seconds()/3600 for p in merged]
  first={}
  for s in sessions:
    for p in prmap(s):
      first[p]=min(first.get(p,s['start']),s['start'])
  stm=[(D(gh[p]['m'])-D(first[p]+':00+00:00')).total_seconds()/3600 for p in merged if D(gh[p]['m'])>D(first[p]+':00+00:00')]
  print(f"== {name}: sessions={len(sessions)} PRs={len(prs)} merged={len(merged)} open={[p for p in prs if gh[p]['state']=='open']} closed_unmerged={[p for p in prs if gh[p]['state']=='closed' and not gh[p]['m']]}")
  print(f"   cost=${cost:.2f}  $/PR={cost/len(prs):.2f}  $/merged={cost/max(1,len(merged)):.2f}  tokens={tok/1e6:.1f}M (in {inn/1e3:.0f}k, out {out/1e3:.0f}k, cw {cw/1e6:.2f}M, cr {cr/1e6:.1f}M) tok/PR={tok/len(prs)/1e6:.2f}M out/PR={out/len(prs)/1e3:.1f}k cw/PR={cw/len(prs)/1e3:.0f}k")
  print(f"   turns/PR={sum(s['turns'] for s in sessions)/len(prs):.0f} pushes/PR={sum(s['pushes'] for s in sessions)/len(prs):.1f} mergemain+rebase/PR={sum(s['mergemain']+s['rebases'] for s in sessions)/len(prs):.1f}")
  if ttm: print(f"   open->merge h median={st.median(ttm):.1f} p75={sorted(ttm)[int(.75*len(ttm))]:.1f} max={max(ttm):.1f}; steward start->merge median={st.median(stm) if stm else 0:.1f}h")
  print(f"   peak ctx max={max(s['peak'] for s in sessions)/1e3:.0f}k median={st.median(s['peak'] for s in sessions)/1e3:.0f}k; compactions={sum(s['compact'] for s in sessions)}; commits/PR median={st.median(gh[p]['commits'] for p in prs)}")
sh=[r for r in rows if r['id'] in shared_map]
summarize('SHARED (all)',sh,lambda s:shared_map[s['id']])
summarize('SHARED batch steward',[r for r in sh if r['id']==big],lambda s:shared_map[s['id']])
per=[r for r in rows if r['id'] not in shared_map and r['pr']]
done=[r for r in per if not r['start'].startswith('2026-12-09T15')]
summarize('PER-PR (all, excl 12-09 15:49 batch)',done,lambda s:[s['pr']])
summarize('PER-PR 12-02',[r for r in done if r['start'].startswith('2026-12-02')],lambda s:[s['pr']])
summarize('PER-PR 12-05..12-06 (pre-MQ)',[r for r in done if r['start'][:10] in('2026-12-05','2026-12-06')],lambda s:[s['pr']])
summarize('PER-PR 12-07..12-09 (MQ)',[r for r in done if r['start'][:10]>='2026-12-07'],lambda s:[s['pr']])
tb=[r for r in per if r['start'].startswith('2026-12-09T15')]
print('12-09 15:49 batch', len(tb), 'sessions, $',round(sum(r['cost'] for r in tb),2), [ (r['pr'],gh[r['pr']]['state'],gh[r['pr']]['ms']) for r in tb])
print('min per-PR session cost',min(r['cost'] for r in per),'median',st.median(r['cost'] for r in done))
print('base ctx (first turn) median', st.median(r['series'][0][1] for r in rows)/1e3,'k')
big_s=[r for r in rows if r['id']==big][0]
print('batch steward context',big_s['series'][0][1]//1000,'k ->',big_s['peak']//1000,'k over',len(shared_map[big]),'PRs =',round((big_s['peak']-big_s['series'][0][1])/len(shared_map[big])/1000,1),'k/PR')
