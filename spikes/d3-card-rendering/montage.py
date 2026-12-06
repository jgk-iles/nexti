# side-by-side Chromium | Blitz, cropped to 1200x700 each
from PIL import Image
import sys, glob
names = sorted({p.split('/')[-1].split('.')[0] for p in glob.glob('/tmp/spike/out/*.png') if p.count('.') == 2})
for n in names:
    a = Image.open(f'/tmp/spike/out/{n}.chromium.png').convert('RGB').crop((0, 0, 1200, 700))
    b = Image.open(f'/tmp/spike/out/{n}.blitz.png').convert('RGB').crop((0, 0, 1200, 700))
    m = Image.new('RGB', (2420, 700), (255, 0, 0)); m.paste(a, (0, 0)); m.paste(b, (1220, 0))
    m = m.resize((1210, 350)); m.save(f'/tmp/spike/out/cmp-{n}.png')
print(names)
