"""Bundle verified offline installers and regular SVGs for editable React controls."""
from pathlib import Path
import hashlib, json, re, subprocess, sys, tarfile, tempfile
from xml.etree import ElementTree

HERE = Path(__file__).resolve().parent
ENGINE = HERE.parents[1] / 'crates/engine/src'
ORDER = ('phosphor', 'bootstrap', 'hugeicons')


def files(folder, lib, dest):
    # Read the same release pins as the engine. No package scripts or path extraction.
    pins = re.findall(r'id: "(\w+)",\s*name: "[^"]+".*?url: "(https://registry.npmjs.org/[^"]+)",\s*size: ([\d_]+),\s*sha256: "([a-f0-9]+)"', (ENGINE / "icons.rs").read_text(), re.S)
    url, size, digest = next(row[1:] for row in pins if row[0] == lib)
    archive = folder / (lib + '.tgz')
    if archive.stat().st_size != int(size) or hashlib.sha256(archive.read_bytes()).hexdigest() != digest:
        raise ValueError('Package verification failed for ' + lib)
    (dest / archive.name).write_bytes(archive.read_bytes())
    license_text = None
    with tarfile.open(archive, 'r:gz') as bundle:
        for item in bundle:
            if not item.isfile() or item.size > 262144:
                continue
            if item.name in ('package/LICENSE', 'package/LICENSE.md'):
                license_text = bundle.extractfile(item).read()
            elif lib == 'hugeicons':
                if item.name.startswith('package/dist/esm/') and item.name.endswith('Icon.js'):
                    yield item.name, bundle.extractfile(item).read()
            else:
                prefix = 'package/assets/regular/' if lib == 'phosphor' else 'package/icons/'
                if item.name.startswith(prefix) and item.name.endswith('.svg'):
                    name = item.name[len(prefix):-4]
                    if lib == 'bootstrap' and name.endswith('-fill'):
                        continue
                    if re.fullmatch('[a-z0-9-]{1,64}', name):
                        yield name, bundle.extractfile(item).read()
    if not license_text:
        raise ValueError('Missing licence for ' + lib)
    (dest / (lib + '-LICENSE.txt')).write_bytes(license_text)
    print(lib, url, digest)


def decode_hugeicons(pairs):
    stream = bytearray()
    for name, data in pairs:
        stream.extend(name.encode() + b'\0' + data + b'\0')
    with tempfile.TemporaryDirectory() as temp:
        tool = str(Path(temp) / 'decode')
        subprocess.run(['rustc', '--edition=2024', str(HERE / 'pack-hugeicons.rs'), '-o', tool], check=True)
        values = subprocess.run([tool], input=stream, stdout=subprocess.PIPE, check=True).stdout.split(b'\0')
    for path, data in zip(values[::2], values[1::2]):
        yield path.decode().removeprefix('regular/').removesuffix('.svg'), data


def jsx(data):
    root = ElementTree.fromstring(data)
    fields = {'d','x','y','width','height','cx','cy','r','rx','ry','opacity','transform','fill','stroke','stroke-width','stroke-linecap','stroke-linejoin','clip-rule','fill-rule','fill-opacity'}
    result = []
    for child in root:
        tag = child.tag.split('}')[-1]
        if tag not in ('path','circle','ellipse','rect') or len(child):
            raise ValueError('Unsupported icon geometry')
        attrs = []
        for key, value in child.attrib.items():
            if key not in fields or not re.fullmatch('[a-zA-Z0-9 .,+()-]+', value):
                raise ValueError((key, value))
            attrs.append(re.sub('-([a-z])', lambda m: m[1].upper(), key) + '=' + json.dumps(value))
        result.append('<' + tag + ' ' + ' '.join(attrs) + ' />')
    return [root.attrib['viewBox'], root.get('fill','currentColor'), ''.join(result)]


def pack(folder, dest):
    dest.mkdir(parents=True, exist_ok=True)
    db = {}
    for lib in ORDER:
        items = files(folder, lib, dest)
        if lib == 'hugeicons':
            items = decode_hugeicons(items)
        db[lib] = {name: jsx(data) for name, data in items}
        if not db[lib]:
            raise ValueError('Empty ' + lib)
    roles = json.loads((ENGINE / 'button_icons.json').read_text())
    (dest / 'actions.txt').write_text(', '.join(sorted(roles)))
    (dest / 'catalog.json').write_text(json.dumps({'roles':roles,'icons':db},separators=(',', ':')))
    print({k:len(v) for k,v in db.items()})


if __name__ == '__main__':
    pack(*map(Path,sys.argv[1:]))
