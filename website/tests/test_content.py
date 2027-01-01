"""Keep navigation and source-backed documentation examples consistent."""
from collections import Counter
import json
from pathlib import Path
import re
import tomllib
import unittest
from urllib.parse import unquote, urlsplit

from markdown_it import MarkdownIt

ROOT = Path(__file__).resolve().parents[2]


def normalize(text):
    return '\n'.join(line.strip() for line in text.splitlines() if line.strip())


class ContentTests(unittest.TestCase):
    def setUp(self):
        self.config = json.loads((ROOT / 'website/site.json').read_text())

    def test_sections_cover_each_guide_once(self):
        guides = [key for key, _, _ in self.config['guides']]
        grouped = [key for section in self.config['sections'] for key in section['pages']]
        self.assertEqual(len(guides), len(set(guides)))
        self.assertTrue(all(section['title'] and section['pages'] for section in self.config['sections']))
        self.assertEqual(Counter(grouped), Counter(guides))
        self.assertEqual([section['title'] for section in self.config['sections']],
                         ['Tutorials', 'How-to guides', 'Architecture', 'Reference', 'Examples'])
        self.assertEqual(self.config['sections'][0]['pages'][:3],
                         ['getting-started', 'firmware', 'blinky'])
        self.assertEqual(self.config['sections'][3]['pages'], ['status', 'design-tradeoffs'])
        self.assertEqual(grouped, guides)

    def test_all_guide_sources_have_navigation(self):
        sources = {path.stem for path in (ROOT / 'website/guide').glob('*.md')}
        self.assertEqual(sources, {key for key, _, _ in self.config['guides']})
        self.assertTrue({'overview', 'getting-started', 'status', 'examples', 'standard-library'} <= sources)

    def test_public_crates_are_listed_in_api_catalog(self):
        catalog = json.loads((ROOT / 'website/api.json').read_text())
        documented = {package['path'] for group in catalog['groups'] for package in group['packages']}
        expected = {'platform/device'}
        for layer in ('hal', 'service', 'driver', 'shared'):
            for manifest in (ROOT / layer).glob('*/Cargo.toml'):
                package = tomllib.loads(manifest.read_text())
                source = manifest.parent / package.get('lib', {}).get('path', 'src/lib.rs')
                if source.is_file():
                    expected.add(manifest.parent.relative_to(ROOT).as_posix())
        self.assertEqual(expected, documented)

    def test_reading_path_links_exist(self):
        md = MarkdownIt('commonmark')
        sources = sorted((ROOT / 'website/guide').glob('*.md'))
        sources += [ROOT / 'README.md', ROOT / 'docs/README.md']
        for source in sources:
            for token in md.parse(source.read_text()):
                for child in token.children or []:
                    if child.type != 'link_open':
                        continue
                    href = child.attrGet('href')
                    parts = urlsplit(href)
                    if parts.scheme or parts.netloc or not parts.path:
                        continue
                    target = (source.parent / unquote(parts.path)).resolve()
                    self.assertTrue(target.is_relative_to(ROOT), (source, href))
                    self.assertTrue(target.exists(), (source, href))

    def test_application_excerpt_matches_implementation(self):
        guide = (ROOT / 'website/guide/getting-started.md').read_text()
        source = (ROOT / 'examples/basic-firmware/src/main.rs').read_text()
        match = re.search(r'```rust\n(.*?)\n```', guide, re.S)
        self.assertIsNotNone(match)
        self.assertEqual(normalize(match.group(1)), normalize(source))

    def test_worker_excerpt_matches_implementation(self):
        guide = (ROOT / 'website/guide/worker.md').read_text()
        source = (ROOT / 'examples/basic-firmware/examples/worker.rs').read_text()
        match = re.search(r'```rust\n(.*?)\n```', guide, re.S)
        self.assertIsNotNone(match)
        self.assertIn(normalize(match.group(1)), normalize(source))
        self.assertIn('sync_channel(4)', source)
        self.assertIn('.join()', source)
        self.assertIn('drop(sender);', source)

    def test_default_guide_is_domain_neutral(self):
        for name in ('getting-started', 'overview',
                     'standard-library', 'services', 'hardware', 'profiles', 'firmware'):
            text = (ROOT / 'website/guide' / f'{name}.md').read_text()
            if name == 'overview':
                # These two worked paths use concrete devices to show the hardware boundary.
                text = re.sub(r'(?ms)^### (?:UART|IMU)\n.*?(?=^#{1,3} |\Z)', '', text)
            self.assertNotRegex(text, r'(?i)\b(?:fusion|gnss|imu|robotics)\b', name)
            # The profile guide may select a demo application as a build target;
            # the default guide should keep Cargo examples independent of that package.
            self.assertNotRegex(text, r'(?:-p|--package)\s+event-demo\b', name)
        for name in ('README.md', 'website/layout.html'):
            text = (ROOT / name).read_text()
            self.assertNotRegex(text, r'(?i)\b(?:fusion|gnss|imu|robotics)\b', name)

    def test_reference_groups_are_valid_and_unique(self):
        pages = [name for group in self.config['reference_groups'] for name in group['pages']]
        self.assertEqual(len(pages), len(set(pages)))
        sources = self.config.get('reference_sources', {})
        expected = {path.relative_to(ROOT / "docs").as_posix()
                    for path in (ROOT / "docs").rglob("*.md")} | sources.keys()
        self.assertEqual(set(pages), expected)
        self.assertTrue(all(group.get('section', 'Reference') in
                            {section['title'] for section in self.config['sections']}
                            for group in self.config['reference_groups']))
        for name in pages:
            self.assertTrue(self.config['reference_descriptions'].get(name), name)
        for name in self.config['reference_descriptions']:
            self.assertTrue((ROOT / (name if name in sources else 'docs/' + name)).is_file(), name)

    def test_firmware_coverage_matrix_matches_workspace_inventory(self):
        patterns = tomllib.loads((ROOT / 'Cargo.toml').read_text())['workspace']['members']
        members = {path.relative_to(ROOT).as_posix() for pattern in patterns for path in ROOT.glob(pattern) if path.is_dir()}
        matrix = (ROOT / 'docs/test-coverage.md').read_text()
        for directory, heading in (
            ('driver', 'Drivers'), ('hal', 'HALs'),
            ('service', 'Services'), ('app', 'Applications'),
        ):
            section = matrix.split(f'## {heading}\n', 1)[1].split('\n## ', 1)[0]
            rows = re.findall(r'^\| `([^`]+)` \|', section, re.M)
            expected = [member.split('/', 1)[1] for member in members
                        if member.startswith(f'{directory}/')]
            self.assertEqual(Counter(rows), Counter(expected), heading)

    def test_documented_std_cases_exist(self):
        source = (ROOT / 'app/std-demo/src/main.rs').read_text()
        cases = set(re.findall(r'\("([a-z]+)", (?:collections|concurrency)::', source))
        self.assertIn('channels', cases)
        command = r'(?:cargo [^\n`]* -p std-demo|std_demo)\b[^\n`]* --case ([a-z]+)'
        for guide in (ROOT / 'website/guide').glob('*.md'):
            for case in re.findall(command, guide.read_text()):
                self.assertIn(case, cases | {'all'}, (guide.name, case))

    def test_firmware_demos_are_embedded_on_their_guides(self):
        layout = (ROOT / 'website/layout.html').read_text()
        script = (ROOT / 'website/static/site.js').read_text()
        self.assertIn("frame-src 'none'", layout)
        self.assertIn("route in ('guide/motion-tracker/', 'guide/sensor-bus/', 'guide/home-cam/', 'guide/smartwatch/', 'guide/voice-wearable/') %}frame-src 'self'", layout)
        self.assertNotIn('<iframe', layout.lower())
        tracker = (ROOT / 'website/tracker-demo.html').read_text()
        self.assertIn('data-src="{{ demo_url }}"', tracker)
        self.assertNotRegex(tracker, r'\s+src=')
        imu = (ROOT / 'website/imu-demo.html').read_text()
        self.assertIn('src="{{ demo_url }}"', imu)
        self.assertIn('loading="lazy"', imu)
        self.assertNotIn('<details', imu)
        camera = (ROOT / 'website/camera-demo.html').read_text()
        self.assertIn('src="{{ demo_url }}"', camera)
        self.assertIn('loading="lazy"', camera)
        self.assertNotRegex(script, r'createElement\([\'\"]iframe[\'\"]\)')


if __name__ == '__main__':
    unittest.main()
