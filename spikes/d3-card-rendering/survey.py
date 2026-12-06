import sys, re, os, collections
root = sys.argv[1]
rows=[]
for dp, dn, fn in os.walk(root):
    if '.git' in dp: continue
    for f in fn:
        if not (f.endswith('.html') or f.endswith('.css')): continue
        p=os.path.join(dp,f); s=open(p,errors='ignore').read()
        scripts=re.findall(r'<script[^>]*>(.*?)</script>', s, re.S|re.I)
        js='\n'.join(scripts)
        feats=dict(
          script=len(scripts), js_lines=js.count('\n'),
          ext_script=len(re.findall(r'<script[^>]+src=', s, re.I)),
          storage=bool(re.search(r'localStorage|sessionStorage|indexedDB', js)),
          network=bool(re.search(r'fetch\(|XMLHttpRequest|https?://', js)),
          events=bool(re.search(r'addEventListener|onclick|onkeydown|onkeyup', s)),
          flex='flex' in s, grid=bool(re.search(r'display:\s*grid',s)), fixed=bool(re.search(r'position:\s*(fixed|sticky)',s)),
          vars='var(--' in s, media='@media' in s, anim=bool(re.search(r'@keyframes|transition',s)),
          font_face='@font-face' in s, night=bool(re.search(r'night_?mode',s,re.I)),
          mathjax=bool(re.search(r'\\\(|\\\[|MathJax',s)), svg='<svg' in s, pseudo='::before' in s or ':before' in s or '::after' in s)
        rows.append((os.path.relpath(p,root),feats))
for p,f in rows:
    print(f"{p[:70]:70} " + " ".join(k if v is True else (f"{k}={v}" if v not in (False,0) else "") for k,v in f.items()).replace("  "," "))
