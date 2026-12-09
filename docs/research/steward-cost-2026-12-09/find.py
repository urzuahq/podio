import argparse,json,os,glob,re
ap=argparse.ArgumentParser(description='List Claude Code sessions whose first user message mentions a steward.')
ap.add_argument('--roots',nargs='+',required=True,help='directories holding per-project transcript folders')
ap.add_argument('--project-filter',required=True,help='substring a project folder name must contain')
a=ap.parse_args()
out=[]
for r in a.roots:
  for d in os.listdir(r):
    if a.project_filter not in d: continue
    for f in glob.glob(os.path.join(r,d,'*.jsonl')):
      first=None
      try:
        with open(f) as fh:
          for i,line in enumerate(fh):
            if i>60: break
            try: o=json.loads(line)
            except: continue
            if o.get('type')=='user' and not o.get('isMeta'):
              c=o.get('message',{}).get('content')
              if isinstance(c,list):
                c=' '.join(x.get('text','') for x in c if isinstance(x,dict) and x.get('type')=='text')
              if c and not c.startswith('<'):
                first=c; ts=o.get('timestamp'); break
      except Exception as e: continue
      if first and re.search(r'\bsteward',first[:600],re.I):
        out.append((ts,f,os.path.getsize(f),first[:300].replace('\n',' ')))
out.sort()
for o in out: print(o[0],o[2],o[1]); print('   ',o[3])
print(len(out))
