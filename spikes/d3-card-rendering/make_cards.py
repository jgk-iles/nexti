# Spike helper: build reviewer-like card HTML files from real templates (crude
# Anki template filling, good enough to compare renderers).
import re, json, os, sys
C = '/tmp/corpus'; OUT = '/tmp/spike/cards'
def cloze(text, ord_=1, back=False):
    def rep(m):
        n, body, hint = int(m.group(1)), m.group(2), m.group(4)
        if n != ord_: return body
        if back: return f'<span class="cloze" data-ordinal="{n}">{body}</span>'
        return f'<span class="cloze" data-cloze="{body}" data-ordinal="{n}">[{hint or "..."}]</span>'
    return re.sub(r'\{\{c(\d+)::(.*?)(::(.*?))?\}\}', rep, text)
def fill(tpl, fields, back=False, front=''):
    tpl = tpl.replace('{{FrontSide}}', front)
    for _ in range(3):
        tpl = re.sub(r'\{\{#([^}]+)\}\}(.*?)\{\{/\1\}\}', lambda m: m.group(2) if fields.get(m.group(1).strip()) else '', tpl, flags=re.S)
        tpl = re.sub(r'\{\{\^([^}]+)\}\}(.*?)\{\{/\1\}\}', lambda m: '' if fields.get(m.group(1).strip()) else m.group(2), tpl, flags=re.S)
    def var(m):
        parts = m.group(1).split(':'); name = parts[-1].strip()
        v = fields.get(name, '')
        if 'cloze' in parts: v = cloze(v, 1, back)
        return v
    return re.sub(r'\{\{([^}]+)\}\}', var, tpl)
def page(name, css, body, head=''):
    html = f'<!doctype html><html><head><meta charset="utf-8"><style>{css}</style>{head}</head><body class="card card1"><div id="qa">{body}</div></body></html>'
    open(os.path.join(OUT, name), 'w').write(html)

STOCK_CSS = '.card { font-family: arial; font-size: 20px; text-align: center; color: black; background-color: white; }\n.cloze { font-weight: bold; color: blue; }\n.nightMode .cloze { color: lightblue; }'
# 1 basic
page('01-basic.html', STOCK_CSS, fill('{{Front}}<hr id=answer>{{Back}}', {'Front': 'What is the capital of <b>Australia</b>?', 'Back': 'Canberra'}))
# 2 cloze with formatting, list and table
txt = 'The <i>mitochondria</i> is the {{c1::powerhouse::organelle role}} of the cell.<ul style="text-align:left"><li>Makes ATP</li><li>Has its own DNA</li></ul><table border=1 style="margin:auto;border-collapse:collapse"><tr><th>Complex</th><th>Name</th></tr><tr><td>I</td><td>NADH dehydrogenase</td></tr><tr><td>IV</td><td>Cytochrome c oxidase</td></tr></table>'
page('02-cloze.html', STOCK_CSS, fill('{{cloze:Text}}<br>{{Extra}}', {'Text': txt, 'Extra': '<span style="color:#888;font-size:14px">Source: lecture 3</span>'}))
# 3/4 math: MathJax (JS) versus pre-rendered MathML (filled in by mathml step)
math_src = r'Solve \(ax^2+bx+c=0\): \[x=\frac{-b\pm\sqrt{b^2-4ac}}{2a}\] and \(\sum_{k=1}^{n} k = \frac{n(n+1)}{2}\)'
page('03-mathjax.html', STOCK_CSS, math_src, head='<script src="/tmp/spike/vendor/package/es5/tex-svg.js"></script>'.replace('/tmp/spike/vendor', 'file:///tmp/spike/vendor'))
open('/tmp/spike/math_src.txt', 'w').write(math_src)
# 5 ultimate geography flag (front + back)
ug = C + '/ultimate-geography/src/note_models'
tpl = open(ug + '/templates/base/Flag - Country [__LANGUAGE_CODE__].html').read()
tpl = tpl.replace('__TEXT_DIRECTION__', 'ltr').replace('__FLAG_TRANSLATION__', 'Flag').replace('__FLAG_SIMILARITY_TRANSLATION__', 'Similar to Bangladesh')
qt, at = [s.strip() for s in tpl.split('\n--\n')]
f = {'Country': 'Japan', 'Country info': 'Island country in East Asia', 'Flag': '<img src="ug-flag-japan.svg">', 'Flag similarity': 'y'}
page('05-geo-back.html', open(ug + '/style.css').read(), fill(at, f, back=True))
# 6 AnKingOverhaul back side (heavy JS)
ak = C + '/AnKing-Note-Types/Note Types/AnKingOverhaul'
fields = {'Text': 'The {{c1::sinoatrial node}} is the primary pacemaker of the heart.', 'Extra': 'Located in the right atrium near the SVC.', 'First Aid': 'FA 2024 p. 291', 'Tags': '#AK_Step1_v12::#B&B::Cardio ::#AK_Step1_v12::^Systems::Cardio', 'Lecture Notes': 'Phase 4 depolarisation via I<sub>f</sub>.'}
front = fill(open(ak + '/Front Template.html').read(), fields)
page('06-anking-back.html', open(ak + '/Styling.css').read(), fill(open(ak + '/Back Template.html').read(), fields, back=True, front=front))
# 7 Japanese ruby + vertical text
page('07-ruby.html', STOCK_CSS + '\n.jp{font-size:40px}.v{writing-mode:vertical-rl;height:220px;margin:auto;font-size:28px}', '<div class=jp><ruby>日本語<rt>にほんご</rt></ruby>を<ruby>勉強<rt>べんきょう</rt></ruby>する</div><hr><div class=v>縦書きのテキスト</div>')
# 8 user CSS: flex/grid/fonts/variables/night mode/floats
css8 = STOCK_CSS + ''':root{--accent:#c2185b}.grid{display:grid;grid-template-columns:repeat(3,1fr);gap:8px;margin:12px}.grid div{background:var(--accent);color:#fff;border-radius:8px;padding:10px}
.float{float:left;width:120px;height:80px;background:#ddd;margin:0 10px 6px 0}.box{text-align:left;max-width:460px;margin:auto;box-shadow:0 2px 8px rgba(0,0,0,.3);padding:12px;border-radius:12px}
.tag{display:inline-flex;gap:4px;align-items:center;border:1px solid var(--accent);border-radius:999px;padding:2px 10px;font-size:14px}'''
page('08-user-css.html', css8, '<div class=grid><div>verb</div><div>noun</div><div>adj</div></div><div class=box><div class=float></div>Floated box beside wrapping paragraph text which should flow around the grey block on its right side, as in many vocab cards with an image.</div><p><span class=tag>● N5</span> <span class=tag>● JLPT</span></p>')
print(sorted(os.listdir(OUT)))
