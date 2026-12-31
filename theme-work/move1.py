import re

def read(p): return open(p, encoding='utf8').read()
def write(p, c): open(p, 'w', encoding='utf8', newline='').write(c)

src = 'crates/app/examples/pbz/'
dst = 'crates/app/src/panels/'

# --- feed.rs: no crate refs — copy verbatim
write(dst + 'feed.rs', read(src + 'feed.rs'))

# --- center.rs: crate::ellipsize -> super::ellipsize, crate::feed -> super::feed, crate::outline -> super::outline
c = read(src + 'center.rs')
c = c.replace('crate::ellipsize', 'super::ellipsize')
c = c.replace('crate::feed::', 'super::feed::')
c = c.replace('crate::outline', 'super::outline')
write(dst + 'center.rs', c)

# --- controls.rs: crate::outline -> super::outline
c = read(src + 'controls.rs')
c = c.replace('crate::outline', 'super::outline')
write(dst + 'controls.rs', c)

# --- popup.rs (was panels.rs): crate::center:: -> super::center::, crate::controls:: -> super::controls::, crate::outline -> super::outline
c = read(src + 'panels.rs')
c = c.replace('crate::center::', 'super::center::')
c = c.replace('crate::controls::', 'super::controls::')
c = c.replace('crate::outline', 'super::outline')
write(dst + 'popup.rs', c)
print('copied')
