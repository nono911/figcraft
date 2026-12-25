"""Offline unified project conversion and literal shared-source contracts."""

import json
from pathlib import Path
import tempfile
import unittest

from react_project.convert import convert, extract_shared, page_fragment
from unified_components import COMPONENT_FILE, EMPTY_MODULE, SharedComponents, add_definition, write_page_import


class UnifiedProjectTest(unittest.TestCase):
    def test_convert_and_expand_identical_static_subtrees(self):
        static = '<section style="padding: 12px"><div>' + '<p>Repeated text</p>' * 18 + '</div></section>'
        interactive = '<button onclick="{{save}}">' + static + '</button>'
        source = '<html><head></head><body><x-dc><helmet></helmet>' + static + interactive + '</x-dc>' + (
            '<script type="text/x-dc">class Component extends DCLogic {}</script></body></html>'
        )
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            original, project = root / 'source', root / 'project'
            original.mkdir()
            pages = ['A.dc.html', 'B.dc.html']
            for page in pages:
                (original / page).write_text(source, encoding='utf-8')
            (original / 'assets').mkdir()
            (original / 'assets/asset.svg').write_text('<svg/>')
            (original / '.figcraft-code-preview-id').write_text('a' * 32)
            canvas = {'pages': [], 'artboards': [{'file': pages[0], 'x': 3, 'w': 99}]}
            (original / '.figcraft-import.json').write_text(json.dumps(canvas))
            convert(original, project, [])
            manifest = json.loads((project / '.figcraft-react.json').read_text())
            self.assertTrue(manifest['unified'])
            self.assertEqual(manifest['pages'], pages)
            self.assertFalse((project / '.figcraft-import.json').exists())
            self.assertNotIn('.figcraft-import.json', manifest['originalFiles'])
            self.assertEqual(json.loads((project / '.figcraft/canvas.json').read_text()), canvas)
            mapping = json.loads((project / '.figcraft/mapping.json').read_text())
            self.assertEqual(mapping['pages'][pages[0]]['artboards'], canvas['artboards'])
            self.assertEqual(mapping['sourceId'], 'a' * 32)
            registry = SharedComponents((project / COMPONENT_FILE).read_text())
            self.assertGreater(len(registry.definitions), 0)
            self.assertEqual((project / 'assets/asset.svg').read_bytes(), (original / 'assets/asset.svg').read_bytes())
            for page in pages:
                self.assertEqual((project / page).read_bytes(), (original / page).read_bytes())
                tsx = (project / mapping['pages'][page]['source']).read_text()
                fragment = tsx.split('/* @canvas */')[1].split('/* @endcanvas */')[0].strip()
                self.assertTrue(registry.expand(fragment).instances)
                self.assertEqual(registry.expand(fragment).text, page_fragment(original / page)[0])

    def test_semantic_tags_and_literal_ampersands_round_trip_through_shared_jsx(self):
        from react_source import JsxDocument, parse_page

        body = ('<section><u><u style="width:32%"></u></u><output>32%</output>'
                '<mark>Q&A &amp; &#65; ไทย</mark><time datetime="12:30">12:30</time><hr>'
                + '<p>Repeated text</p>' * 12 + '</section>')
        html = '<x-dc><helmet></helmet>' + body + '</x-dc>'
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory) / 'source'
            root = Path(directory) / 'project'
            source.mkdir()
            for name in ('A.dc.html', 'B.dc.html'):
                (source / name).write_text(html, encoding='utf-8')
            convert(source, root, [])
            registry = SharedComponents((root / COMPONENT_FILE).read_text())
            self.assertTrue(registry.definitions)
            _, page = parse_page((root / 'src/pages/A.tsx').read_text(), registry)
            markup = JsxDocument(registry.expand(page.text).text).markup()
            for tag in ('u', 'output', 'mark', 'time', 'hr'):
                self.assertIn(f'<{tag} ', markup)
            self.assertIn('Q&amp;A &amp; A ไทย', markup)
            self.assertIn('datetime="12:30"', markup)
            self.assertNotIn('</hr>', markup)
            self.assertEqual((root / 'A.dc.html').read_text(), html)

    def test_protected_subtrees_remain_inline(self):
        large = '<Div>' + '<P>Repeated content</P>' * 18 + '</Div>'
        binding = large.replace('<Div>', '<Div id="unique">')
        interactive = large.replace('<P>', '<Button onClick="{{save}}">').replace('</P>', '</Button>')
        scoped = '<ScIf value="{{visible}}">' + large + '</ScIf>'
        fragment = '<Page>' + binding + interactive + scoped + '</Page>'
        _, module, _ = extract_shared({'a': fragment, 'b': fragment})
        registry = SharedComponents(module)
        # (Safe, literal descendants of an ID-bearing parent may be reused.)
        for definition in registry.definitions.values():
            self.assertNotIn('id="unique"', definition.body)
            self.assertNotIn('{{save}}', definition.body)
            self.assertNotIn('ScIf', definition.body)

    def test_definition_slot_override_and_source_ranges(self):
        body = '<Div style="padding: 12px"><H2>Heading</H2><Slot /></Div>'
        module = add_definition(EMPTY_MODULE, 'Panel', body)
        registry = SharedComponents(module)
        self.assertTrue(registry.definitions['Panel'].slot)
        page = '<Page><Panel style="padding: 20px"><P>Content</P></Panel></Page>'
        expansion = registry.expand(page)
        self.assertEqual(expansion.text, '<Page><Div style="padding: 20px"><H2>Heading</H2><P>Content</P></Div></Page>')
        self.assertEqual(expansion.instance(expansion.text.index('<Div')), ('Panel', page.index('<Panel')))
        self.assertEqual(expansion.origin(expansion.text.index('<H2')), ('Panel', module.index('<H2')))
        self.assertEqual(expansion.origin(expansion.text.index('<P>')), (None, page.index('<P>')))
        self.assertIn('from "../components/shared"', write_page_import('export default X;\n', 'Panel'))
        self.assertIn('from "../components"', write_page_import('export default X;\n', 'Div'))

    def test_invalid_component_call_rejected(self):
        module = add_definition(EMPTY_MODULE, 'Panel', '<Div>Shared</Div>')
        registry = SharedComponents(module)
        for call in ['<Panel style={value}/>', '<Panel><P>Unexpected child</P></Panel>',
                     '<Panel onClick="{{handler}}" />', '<Unknown />']:
            with self.subTest(call=call), self.assertRaises(ValueError):
                registry.expand('<Page>' + call + '</Page>')
        with self.assertRaises(ValueError):
            add_definition(module, 'Panel', '<Div>Duplicate</Div>')
        with self.assertRaises(ValueError):
            add_definition(module, 'Cycle', '<Div><Cycle /></Div>')


if __name__ == '__main__':
    unittest.main()
