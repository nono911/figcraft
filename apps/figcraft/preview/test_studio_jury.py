import copy
import unittest
import studio_jury as jury


class PeerReview(unittest.TestCase):
    def setUp(self):
        self.people = [dict(order=[j for j in jury.IDS if i != j]) for i in jury.IDS]
        self.votes = [dict(scores=[[9-j, 6, 5+j, 9-j, 7] for j in range(4)]) for _ in jury.IDS]

    def test_real_skill_ids_and_anonymous_voting_pool(self):
        people = jury.panel(dict(category='members', brief='team admin'))
        self.assertEqual(len({p['skill'] for p in people}), 5)
        for i, p in enumerate(people):
            self.assertEqual(p['skill'], p['evidence'][0]['id'])
            self.assertTrue(p['lens'])
            self.assertEqual(sorted(p['order']), self.people[i]['order'])

    def test_vote_map_and_equal_exposure(self):
        result = jury.tally(self.people, self.votes)
        self.assertEqual(result['votes'], [4, 1, 0, 0, 0])
        self.assertEqual(result['averages'][0][0], 9)
        self.assertEqual(result['averages'][1][0], 8.25)
        self.assertEqual(result['winner'], 0)
        for person, ballot in zip(self.people, self.votes):
            person['order'].reverse()
            ballot['scores'].reverse()
        self.assertEqual(jury.tally(self.people, self.votes), result)

    def test_invalid_eligibility(self):
        for order in [[0,2,3,4], [1,2,3], [1,2,2,4], [1,2,3,5]]:
            self.people[0]['order'] = order
            with self.assertRaises(ValueError):
                jury.tally(self.people, self.votes)

    def test_reject_partial_tied_and_out_of_range(self):
        for invalid in [[10], [9]*5, [11]*5, [-1]*5, [True]*5, [0.8]*5]:
            self.votes[0]['scores'][1] = invalid
            with self.assertRaises(ValueError):
                jury.tally(self.people, self.votes)
        with self.assertRaises(ValueError):
            jury.tally(self.people, self.votes[1:])

    def test_source_provenance_and_immutable_inputs(self):
        result = jury.tally(self.people, self.votes)
        studies = [dict(nav=['A'], type='editorial' if i==4 else 'modern', palette=dict(ink=str(i)),
                        blocks=[dict(kind='list', title='team', action='notify', span=12, order=1)]) for i in jury.IDS]
        before = copy.deepcopy(studies)
        mixed = jury.mix(studies, result)
        self.assertEqual(mixed['sources']['type'], 4)
        self.assertEqual(mixed['study']['type'], 'editorial')
        self.assertEqual(mixed['study']['palette'], studies[0]['palette'])
        self.assertEqual(studies, before)

    def test_splice_compatible_component_without_changing_grid(self):
        result = jury.tally(self.people, self.votes)
        studies = [dict(nav=[], type='modern', palette={}, blocks=[
            dict(kind='headline', title='Course', action='Resume', span=8, order=1),
        ]) for i in jury.IDS]
        studies[1]['blocks'][0].update(kind='split', photo='workspace', span=12, order=2)
        mixed = jury.mix(studies, result)
        self.assertEqual(mixed['component']['source'], 1)
        lead = mixed['study']['blocks'][0]
        self.assertEqual((lead['kind'], lead['span'], lead['order']), ('split', 8, 1))
        studies[1]['blocks'][0]['title'] = 'Other course'
        with self.assertRaises(ValueError):
            jury.mix(studies, result)

    def test_no_single_source_relabelled_as_blend(self):
        result = jury.tally(self.people, self.votes)
        repeated = [dict(nav=[], type='modern', palette={}, blocks=[]) for _ in jury.IDS]
        with self.assertRaises(ValueError):
            jury.mix(repeated, result)
        repeated[1]['gap'] = 24
        self.assertEqual(jury.mix(repeated, result)['sources']['gap'], 1)

    def test_remove_author_metadata_and_restrict_media(self):
        block = dict(kind='photo', span=12, photo='file:///bad', title='team')
        study = dict(name='By designer', direction='identity', blocks=[block] * 3)
        out = jury.prepare(dict(studies=[study], brand='team'), 'members')['studies'][0]
        self.assertEqual(out['name'], 'Responsive study')
        self.assertEqual(out['direction'], 'anonymous')
        self.assertEqual(out['blocks'][0]['kind'], 'narrative')

    def test_no_component_preserves_exact_winner_even_with_a_palette_alternative(self):
        result = jury.tally(self.people, self.votes)
        entries = [dict(studies=[dict(nav=[], type='modern', palette={}, blocks=[])]) for _ in jury.IDS]
        for palette in ({}, {'ink': '#223355'}):
            entries[1]['studies'][0]['palette'] = palette
            data, image = jury.finalists(None, entries, result, b'original')
            self.assertFalse(data['eligible'])
            self.assertEqual((data['study'], image), (entries[result['winner']]['studies'][0], b'original'))

    def test_anonymous_finalists_exclude_identical_render_and_balance_positions(self):
        from unittest.mock import patch
        entries = [dict(studies=[dict(name='Responsive study', direction='anonymous', nav=[], type='modern',
                                      palette={}, blocks=[dict(kind='headline', title='Course', action='Resume', span=8)])])
                   for _ in jury.IDS]
        entries[1]['studies'][0]['blocks'][0].update(kind='split', photo='workspace')
        result = jury.tally(self.people, self.votes)
        with patch.object(jury, 'sheet', return_value=b'original') as render:
            data, _ = jury.finalists(None, entries, result, b'original')
            self.assertFalse(data['eligible'])
            render.return_value = b'alternative'
            data, _ = jury.finalists(None, entries, result, b'original')
            anonymous = render.call_args.args[1]['studies'][0]
            self.assertEqual(anonymous['direction'], 'anonymous')
            self.assertEqual(data['study']['direction'], 'jury-blend')
            self.assertTrue(data['eligible'])
            self.assertIn(sum(data['blendFirst']), (2, 3))
