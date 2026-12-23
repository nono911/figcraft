import json
from pathlib import Path
import tempfile
import unittest
import studio_visual as visual


class TestVisual(unittest.TestCase):
    def layout(self):
        return dict(category='analytics', brand='<script src="external">', locale='th', studies=[
            dict(name='ทีม', direction='purpose'+str(i), type='modern', palette=dict(ink='url(file:///etc/passwd)'),
                 blocks=[dict(kind='metric', title='<script>', span=5+i),
                         dict(kind='trend', span=7-i, order=1, values=[20,50]),
                         dict(kind='list', span=12, order=2, items=['ข่าวสาร'])])
            for i in range(3)])

    def test_structure_not_repaint(self):
        data=self.layout()
        data['studies'][2]['blocks']=data['studies'][1]['blocks']
        data['studies'][2]['palette']['ink']='#233344'
        with self.assertRaisesRegex(ValueError,'Repeated structure'):
            visual.parse(json.dumps(data),'analytics')

    def test_generated_input_never_becomes_style_or_code(self):
        data=visual.parse(json.dumps(self.layout()),'analytics')
        doc=visual.document(data,data['studies'][0])
        self.assertIn('&lt;script&gt;',doc)
        self.assertIn('grid-column:span 5',doc)
        self.assertIn('--order:1',doc)
        self.assertNotIn('<script',doc)
        self.assertNotIn('file://',doc)

    def test_invalid_media(self):
        data=self.layout()
        data['studies'][0]['blocks'][0].update(kind='photo',photo='../other')
        with self.assertRaises(ValueError):
            visual.parse(json.dumps(data),'analytics')

    def test_reference_selection(self):
        db={'systems':[{'id':'minimal'},{'id':'dashboard'}],'templates':[{'id':'mobile-app'}]}
        data=visual.select(dict(category='learning',visual=dict(system='dashboard',photos=[],
                           templates=['mobile-app','unknown'])),db)
        self.assertEqual(data['photos'],[])
        self.assertEqual(data['system']['id'],'dashboard')
        self.assertEqual(len(data['templates']),1)
        self.assertEqual(len(data['references']),3)
        self.assertEqual(visual.select({'category':'hospitality'}, {})['photos'][0],'summit')

    def test_bounded_review_paths(self):
        with tempfile.TemporaryDirectory() as folder:
            root=Path(folder)
            (root/'canvas-best.json').write_text('{"round":"../other"}')
            with self.assertRaises(ValueError):
                visual.compare(root)


if __name__=='__main__':
    unittest.main()
