# Turns a clean render into a small DT-style sprite: hard alpha, few colours, dark outline.
import sys
from PIL import Image, ImageEnhance, ImageFilter
src, size, out = sys.argv[1], int(sys.argv[2]), sys.argv[3]
im = Image.open(src).convert('RGB')
lum = im.convert('L')
mask = lum.point(lambda v: 255 if v > 18 else 0)
box = mask.getbbox(); pad = 12
box = (box[0]-pad, box[1]-pad, box[2]+pad, box[3]+pad)
side = max(box[2]-box[0], box[3]-box[1]); cx, cy = (box[0]+box[2])//2, (box[1]+box[3])//2
box = (cx-side//2, cy-side//2, cx+side//2, cy+side//2)
im, mask = im.crop(box), mask.crop(box)
inner = size - 2  # room for the outline
# muted, warmer, a bit flatter: DT's painted look
im = ImageEnhance.Color(im).enhance(0.9)
im = ImageEnhance.Contrast(im).enhance(1.1)
small = im.resize((inner, inner), Image.LANCZOS)
a = mask.resize((inner, inner), Image.BOX).point(lambda v: 255 if v > 110 else 0)
q = small.quantize(colors=16, method=Image.Quantize.MEDIANCUT, dither=Image.Dither.NONE).convert('RGB')
spr = Image.new('RGBA', (size, size), (0, 0, 0, 0))
body = q.convert('RGBA'); body.putalpha(a)
spr.paste(body, (1, 1), body)
# 1-px dark brown outline around the opaque pixels
al = spr.getchannel('A'); grown = al.filter(ImageFilter.MaxFilter(3))
px, ap, gp = spr.load(), al.load(), grown.load()
for y in range(size):
    for x in range(size):
        if gp[x, y] and not ap[x, y]:
            px[x, y] = (34, 22, 10, 255)
spr.save(out)
