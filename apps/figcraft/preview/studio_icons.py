"""Expand explicitly requested StudioIcon actions into self-contained inline SVG JSX."""
import json
import re
import sys
import subprocess
from pathlib import Path

ORDER = ('phosphor', 'bootstrap', 'hugeicons')
NAME = re.compile(r'[a-z0-9-]{1,64}')
LITERAL = re.compile(r"""["'`]((?:(?:phosphor|bootstrap|hugeicons)/)?[a-z0-9-]{1,64})["'`]""")
TAG = re.compile(r"""<StudioIcon\s+name\s*=\s*["']([^"']+)["']""")


def resolve(db, request):
    family, _, role = request.rpartition('/')
    if request.startswith("/") or not NAME.fullmatch(role) or (family and family not in ORDER):
        return None
    for lib in (family,) if family else ORDER:
        icons = db['icons'].get(lib, {})
        for alias in [role, *db['roles'].get(role, [])]:
            if alias in icons:
                return lib, alias, icons[alias]
    return None


def remove_icon_declaration(source, compiler):
    """Drop only top-level ambient stubs for the concrete helper we inject."""
    if 'declare' not in source or 'StudioIcon' not in source:
        return source
    # Parse TSX as data. Work in Node throughout so UTF-16 offsets remain exact.
    script = """
const ts = require(process.argv[1]);
const text = require('fs').readFileSync(0, 'utf8');
const file = ts.createSourceFile('App.tsx', text, ts.ScriptTarget.Latest, false, ts.ScriptKind.TSX);
let out = text;
for (const node of [...file.statements].reverse()) {
  if (!node.modifiers?.some(m => m.kind === ts.SyntaxKind.DeclareKeyword)) continue;
  const variable = ts.isVariableStatement(node) && node.declarationList.declarations.length === 1
      ? node.declarationList.declarations[0] : null;
  const ambient = variable && ts.isIdentifier(variable.name) &&
      variable.name.text === 'StudioIcon' && !variable.initializer;
  if (ambient || (ts.isFunctionDeclaration(node) && node.name?.text === 'StudioIcon' && !node.body)) {
    out = out.slice(0, node.getStart(file)) + out.slice(node.end);
  }
}
process.stdout.write(out);
"""
    return subprocess.run(['node', '-e', script, str(compiler.resolve())], input=source,
                          check=True, timeout=15, capture_output=True, text=True).stdout


def expand(source, db):
    # An icon name is a data key, never a filename. Include each static glyph
    # once. Also accept literal names used in a typed navigation array.
    static = set(TAG.findall(source))
    requests = static if source.count('<StudioIcon') == len(TAG.findall(source)) else set(LITERAL.findall(source)) | static
    glyphs, evidence, missing = [], {}, []
    for key in sorted(requests):
        found = resolve(db, key)
        if not found:
            if key in static:
                missing.append(key)
            continue
        lib, icon, (view, fill, body) = found
        evidence[key] = lib + '/' + icon
        glyphs.append(f'    case "{key}": return <svg {{...props}} data-icon="{lib}/{icon}" viewBox="{view}" fill="{fill}">{body}</svg>')
    if missing or not glyphs:
        raise ValueError('Missing library glyph. Try a catalog name or supply original inline SVG for ' + ', '.join(missing))
    if len(glyphs) > 256:
        raise ValueError('Too many inline icons for one screen')
    code = """
// Studio button artwork. Original geometry and licences are listed in ICONS.md.
function StudioIcon({name, size = 20, className, color = "currentColor"}: {
  name: string; size?: number | string; className?: string; color?: string
}) {
  const props = {width: size, height: size, className, color, "aria-hidden": true, focusable: false}
  switch (name) {
""" + '\n'.join(glyphs) + """
    default: return null
  }
}
"""
    return source.rstrip() + '\n' + code, evidence


def materialize(project, bundle):
    path = project / 'src/App.tsx'
    source = path.read_text(encoding='utf-8')
    if '<StudioIcon' not in source or '// Studio button artwork.' in source:
        return
    db = json.loads((bundle / 'catalog.json').read_text(encoding='utf-8'))
    source = remove_icon_declaration(source, Path(__file__).resolve().parent / 'typescript.js')
    fresh, evidence = expand(source, db)
    notes = ['# Button artwork', ''] + [f'- {name} → {icon}' for name, icon in evidence.items()]
    for lib in ORDER:
        if any(v.startswith(lib + '/') for v in evidence.values()):
            notes += ['', '## ' + lib, '', (bundle / (lib + '-LICENSE.txt')).read_text(encoding='utf-8')]
    (project / 'ICONS.md').write_text('\n'.join(notes), encoding='utf-8')
    path.write_text(fresh, encoding='utf-8')


if __name__ == '__main__':
    materialize(Path(sys.argv[1]), Path(__file__).resolve().parent.parent / 'icons')
