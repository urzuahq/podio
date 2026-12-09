import argparse,json,re,collections,datetime
ap=argparse.ArgumentParser(description='Per-session usage and cost from the transcripts listed by find.py.')
ap.add_argument('listing',help='output of find.py')
ap.add_argument('out',help='rows JSON to write')
ap.add_argument('--repo',help='owner/name of the repository, used to read the PR from the first message')
ap.add_argument('--domain-regex',action='append',default=[r'steward for \*\*(\w+)\*\*'],help='regex whose first group names the steward domain; may repeat')
a=ap.parse_args()
P={'sonnet':dict(i=2,o=10,r=0.10,w5=2.5,w1=4),'opus':dict(i=4,o=20,r=0.20,w5=5,w1=8),'haiku':dict(i=0.1,o=0.5,r=0.01,w5=0.125,w1=0.2)}
def fam(m):
  for k in P:
    if k in (m or ''): return k
  return None
pr_re=re.compile(r'pr=https://[^/]+/%s/pull/(\d+)'%re.escape(a.repo)) if a.repo else None
files=[l.split()[2] for l in open(a.listing) if l.startswith('20')]
rows=[]
for f in files:
  seen={}; models=collections.Counter(); ts=[]; peak=0; compact=0; pushes=0; mergemain=0; rebases=0; prs=set(); first=None; turns=0
  ctx_series=[]
  for line in open(f):
    try:o=json.loads(line)
    except:continue
    t=o.get('timestamp')
    if t: ts.append(t)
    if o.get('type')=='summary' or o.get('isCompactSummary') or (o.get('type')=='system' and o.get('subtype')=='compact_boundary'): compact+=1
    if o.get('type')=='user' and first is None and not o.get('isMeta'):
      c=o['message'].get('content')
      if isinstance(c,list): c=' '.join(x.get('text','') for x in c if isinstance(x,dict) and x.get('type')=='text')
      if c and not c.startswith('<'): first=c
    if o.get('type')=='assistant':
      m=o['message']; mid=m.get('id'); u=m.get('usage')
      if u and mid: seen[mid]=(m.get('model'),u,t)
      for b in m.get('content') or []:
        if isinstance(b,dict) and b.get('type')=='tool_use':
          cmd=json.dumps(b.get('input',{}))
          if 'git push' in cmd: pushes+=1
          if re.search(r'git (merge|pull)[^"]*origin/main|git merge main|merge origin/main',cmd): mergemain+=1
          if re.search(r'git rebase',cmd): rebases+=1
          for n in re.findall(r'pull/(\d+)',cmd)+re.findall(r'gh pr \w+ (\d+)',cmd): prs.add(n)
  tot=collections.Counter(); cost=0
  for mid,(mod,u,t) in seen.items():
    if mod=='<synthetic>': continue
    models[mod]+=1
    cc=u.get('cache_creation') or {}
    w1=cc.get('ephemeral_1h_input_tokens',0); w5=cc.get('ephemeral_5m_input_tokens',0)
    cw=u.get('cache_creation_input_tokens',0) or 0
    if not cc: w5=cw
    tot['in']+=u.get('input_tokens',0) or 0; tot['out']+=u.get('output_tokens',0) or 0
    tot['cw']+=cw; tot['cr']+=u.get('cache_read_input_tokens',0) or 0; tot['w1']+=w1
    ctx=(u.get('input_tokens',0) or 0)+(u.get('cache_read_input_tokens',0) or 0)+cw
    peak=max(peak,ctx); ctx_series.append((t,ctx))
    p=P.get(fam(mod))
    if p: cost+=(u.get('input_tokens',0)*p['i']+u.get('output_tokens',0)*p['o']+(u.get('cache_read_input_tokens',0) or 0)*p['r']+w5*p['w5']+w1*p['w1'])/1e6
  text=first or ''
  m=(pr_re.search(text) if pr_re else None) or re.search(r'pull/(\d+)',text[:800])
  ts.sort()
  span=(datetime.datetime.fromisoformat(ts[-1].replace('Z','+00:00'))-datetime.datetime.fromisoformat(ts[0].replace('Z','+00:00'))).total_seconds()/3600 if ts else 0
  dm=next((x for x in (re.search(r,text) for r in a.domain_regex) if x),None)
  rows.append(dict(id=f.split('/')[-1][:8],start=ts[0][:16] if ts else '',span_h=round(span,1),domain=dm.group(1) if dm else '?',pr=m.group(1) if m else None,
    model=models.most_common(1)[0][0] if models else None,models=dict(models),turns=len(seen),**tot,cost=round(cost,2),peak=peak,compact=compact,pushes=pushes,mergemain=mergemain,rebases=rebases,prs_touched=sorted(prs),
    series=ctx_series[::max(1,len(ctx_series)//12)]))
json.dump(rows,open(a.out,'w'),indent=0)
for r in rows:
  print(r['start'],r['id'],r['domain'],r['pr'],r['model'],'turns',r['turns'],'out',r['out'],'cr',r['cr'],'cw',r['cw'],'$',r['cost'],'peak',r['peak'],'cmp',r['compact'],'span',r['span_h'],'push',r['pushes'],'mm',r['mergemain'],'rb',r['rebases'],'nPR',len(r['prs_touched']))
