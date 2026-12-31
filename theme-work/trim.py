content = open('crates/app/examples/taskbar-preview.rs', encoding='utf8').read()
marker = '/// Trims `text` with an ellipsis'
i = content.find(marker)
assert i > 0, 'marker missing'
keep = content[:i].rstrip() + '\n'
open('crates/app/examples/taskbar-preview.rs', 'w', encoding='utf8', newline='').write(keep)
print('tail trimmed, lines:', keep.count('\n'))
