"""Small negative controls for visual.py, independent of the Vega archive."""
import io
import unittest
import xml.etree.ElementTree as ET

from svg_geometry import walk_svg
from visual import findings


def svg(content):
    return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="10 20 100 80">{content}</svg>'


class GeometryTests(unittest.TestCase):
    def test_transforms_relative_to_nonzero_viewbox(self):
        document = svg('<g transform="translate(10,20) scale(2)">'
                       '<text x="25" y="20">center</text></g>')
        self.assertEqual(walk_svg(ET.fromstring(document)), [('center', .5, .5)])

    def test_new_overlaps_and_clipping(self):
        def check(x):
            document = svg('<text x="20" y="50" textLength="30">A</text>'
                           f'<text x="{x}" y="50" textLength="30">B</text>')
            return findings(io.StringIO(document))[0]
        self.assertFalse(check(60))
        self.assertEqual(check(25), {'overlap:A / B': 1})
        self.assertEqual(check(100), {'outside:B': 1})

    def test_reversed_arrow_is_not_a_translation(self):
        def link(tip, shift=0):
            document = svg(f'<g id="a"/><g id="b"/><g class="link" '
                           f'data-entity-1="a" data-entity-2="b" transform="translate({shift},0)">'
                           f'<path d="M20,50 L80,50"/><polygon points="{tip},50 45,47 45,53"/></g>')
            return findings(io.StringIO(document))[1]
        self.assertEqual(link(80), link(80, 10))
        self.assertNotEqual(link(80), link(20))


if __name__ == '__main__':
    unittest.main()
