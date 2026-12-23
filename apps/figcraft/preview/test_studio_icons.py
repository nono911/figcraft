"""Contract shared by the offline React template and the native icon picker."""
import json
import os
from pathlib import Path
import tempfile
import unittest

import studio_icons as icons


class StudioIconsTests(unittest.TestCase):
    def setUp(self):
        roles = Path(__file__).resolve().parents[3] / 'crates/engine/src/button_icons.json'
        glyph = ['0 0 24 24', 'none', '<path d="M1 1L2 2" />']
        self.db = {'roles': json.loads(roles.read_text()), 'icons': {
            'phosphor': {'pencil-simple': glyph},
            'bootstrap': {'pencil-square': glyph, 'arrow-counterclockwise': glyph},
            'hugeicons': {'pencil': glyph, 'image-01': glyph},
        }}

    @unittest.skipUnless(os.environ.get('FIGCRAFT_TEST_TYPESCRIPT'), 'Requires packaged TypeScript')
    def test_only_remove_top_level_ambient_icon_helper(self):
        compiler = Path(os.environ['FIGCRAFT_TEST_TYPESCRIPT'])
        untouched = ('const label = "🌅 declare function StudioIcon(p: {}): JSX.Element;";\n'
                     'declare function Other(): void;\n'
                     'declare namespace Foo { function StudioIcon(): void; }\n')
        stub = 'declare function StudioIcon(props: {\n name: string; size?: number;\n}): JSX.Element;'
        self.assertEqual(icons.remove_icon_declaration(untouched + stub, compiler), untouched)
        self.assertEqual(icons.remove_icon_declaration(untouched, compiler), untouched)
        prop = 'declare const StudioIcon: React.ComponentType<{name:string}>;'
        self.assertEqual(icons.remove_icon_declaration(untouched + prop, compiler), untouched)
        for keep in ['const StudioIcon = () => null;', 'declare const StudioIcon: Icon, extra: number;']:
            self.assertEqual(icons.remove_icon_declaration(keep, compiler), keep)

    def test_order_alias_and_override(self):
        for name, lib, match in [
            ('edit', 'phosphor', 'pencil-simple'),
            ('bootstrap/edit', 'bootstrap', 'pencil-square'),
            ('undo', 'bootstrap', 'arrow-counterclockwise'),
            ('image', 'hugeicons', 'image-01'),
        ]:
            self.assertEqual(icons.resolve(self.db, name)[:2], (lib, match))
        del self.db['icons']['phosphor']
        self.assertEqual(icons.resolve(self.db, 'edit')[0], 'bootstrap')
        del self.db['icons']['bootstrap']
        self.assertEqual(icons.resolve(self.db, 'edit')[0], 'hugeicons')

    def test_reject_missing_or_unsafe_without_substitution(self):
        for value in ['../edit', '/edit', 'unknown/edit', 'penci', 'phosphor/image']:
            self.assertIsNone(icons.resolve(self.db, value))
            with self.assertRaises(ValueError):
                icons.expand('<StudioIcon name="' + value + '"/>', self.db)

    def test_export_is_self_contained_and_repeatable(self):
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp)
            (p / 'src').mkdir()
            file = p / 'src/App.tsx'
            file.write_text('<><StudioIcon name="edit"/><StudioIcon name="edit"/></>')
            (p / 'catalog.json').write_text(json.dumps(self.db))
            (p / 'phosphor-LICENSE.txt').write_text('test licence')
            icons.materialize(p, p)
            original = file.read_text()
            self.assertEqual(original.count('data-icon="phosphor/pencil-simple"'), 1)
            self.assertIn('test licence', (p / 'ICONS.md').read_text())
            icons.materialize(p, p)
            self.assertEqual(file.read_text(), original)
