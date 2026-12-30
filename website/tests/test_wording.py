"""Check introductory project labeling and preserve existing reader links."""
import json
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[2]


class WordingTests(unittest.TestCase):
    def test_readme_labels_project_once_in_introduction(self):
        text = (ROOT / 'README.md').read_text()
        matches = list(re.finditer(r'\bexperimental\b', text, re.I))
        self.assertEqual(len(matches), 1)
        self.assertLess(matches[0].start(), text.index('## Why this project?'))

    def test_site_label_is_in_homepage_introduction_only(self):
        layout = (ROOT / 'website/layout.html').read_text()
        self.assertEqual(len(re.findall(r'\bexperimental\b', layout, re.I)), 1)
        lead = re.search(r'<p class="lead">(.*?)</p>', layout, re.S)
        self.assertIsNotNone(lead)
        self.assertRegex(lead.group(1), r'\bexperimental\b')
        for element in ('header', 'footer'):
            for content in re.findall(rf'<{element}\b[^>]*>(.*?)</{element}>', layout, re.S):
                self.assertNotRegex(content, r'(?i)\bexperiment(?:al)?\b')

    def test_project_identity_is_independent_of_target_os(self):
        readme = (ROOT / 'README.md').read_text().split('## Getting started', 1)[0]
        layout = (ROOT / 'website/layout.html').read_text()
        headline = re.search(r'<h1 id="project-title">(.*?)</h1>', layout, re.S).group(1)
        lead = re.search(r'<p class="lead">(.*?)</p>', layout, re.S).group(1)
        footer = re.search(r'<footer\b[^>]*>(.*?)</footer>', layout, re.S).group(1)
        description = json.loads((ROOT / 'website/site.json').read_text())['description']
        for identity in (readme, headline, lead, footer, description):
            self.assertNotRegex(identity, r'(?i)\bnuttx\b')
        for identity in (readme, lead, footer, description):
            self.assertIn('independent', identity.lower())

    def test_existing_camera_fragment_remains_available(self):
        examples = (ROOT / 'website/guide/examples.md').read_text()
        self.assertIn('id="experimental-iot-camera"', examples)
        self.assertIn('## IoT camera', examples)


if __name__ == '__main__':
    unittest.main()
