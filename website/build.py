#!/usr/bin/env python3
"""Build the NXRS static website from guides and the existing docs tree.

No network requests, Rust build, source mutation, or deployment happen here.
Every docs/*.md page is rendered from its original file. Repository-only links
remain GitHub links; the source documents are not copied into a second manual.
"""
from __future__ import annotations

import argparse
import hashlib
import html
import json
import os
from pathlib import Path
import posixpath
import re
import shutil
import sys
from urllib.parse import quote, unquote, urlsplit, urlunsplit

from jinja2 import Environment, FileSystemLoader, StrictUndefined, select_autoescape
from markdown_it import MarkdownIt
from pygments import highlight
from pygments.formatters import HtmlFormatter
from pygments.lexers import get_lexer_by_name
from pygments.style import Style
from pygments.token import Comment, Error, Generic, Keyword, Name, Number, Operator, String, Token
from pygments.util import ClassNotFound

sys.path.insert(0, str(Path(__file__).resolve().parent))
from build_api import load_catalog, validate_artifact
import tracker_demo
import imu_demo
import camera_demo
import wearable_demo

ROOT = Path(__file__).resolve().parents[1]
MEDIA = {'.svg', '.png', '.jpg', '.jpeg', '.gif', '.webp', '.avif'}


def base_path(value: str) -> str:
    if not re.fullmatch(r'/[A-Za-z0-9_/-]*', value) or '//' in value or '..' in value:
        raise ValueError('base path must be a simple absolute URL path')
    return value.rstrip('/') + '/'


def slug(text: str) -> str:
    text = re.sub(r'[^\w\s-]', '', text.lower(), flags=re.UNICODE)
    return re.sub(r'\s', '-', text)


def plain(token) -> str:
    return ''.join(' ' if child.type in {'softbreak', 'hardbreak'} else child.content
                   for child in (token.children or [])
                   if child.type in {'text', 'code_inline', 'image', 'softbreak', 'hardbreak'})


class CodeStyle(Style):
    """NXRS light-theme syntax colors on the pale code surface."""
    background_color = '#f5f8fa'
    styles = {
        Token: '#182c3d',
        Comment: 'italic #536879',
        Keyword: 'bold #245b88',
        Name.Class: '#245b88',
        Name.Function: '#245b88',
        Name.Builtin: '#245b88',
        String: '#88441f',
        Number: '#23674a',
        Operator: '#354b5a',
        Error: '#a02323',
        Generic.Error: '#a02323',
        Generic.Output: '#536879',
    }


def highlight_code(code: str, language: str, _attrs: str = '') -> str:
    try:
        lexer = get_lexer_by_name(language or 'text')
    except ClassNotFound:
        return ''  # Markdown-it safely escapes unsupported fenced languages.
    return highlight(code, lexer, HtmlFormatter(nowrap=True))


def api_navigation(content: str, relative: str) -> str:
    """Apply NXRS branding while retaining rustdoc navigation and symbol search."""
    depth = len(Path(relative).parts) - 1
    api_home = '../' * depth + 'index.html'
    site_home = '../' * (depth + 1)
    mark = f'{site_home}assets/docs/assets/nxrs-mark.svg'
    logo = f'{site_home}assets/docs/assets/nxrs-logo.svg'
    navigation = (f'<nav class="nxrs-api-nav" aria-label="NXRS documentation">'
                  f'<a class="nxrs-api-brand" href="{site_home}" aria-label="NXRS home">'
                  f'<img src="{logo}" alt="NXRS" width="112" height="40"></a>'
                  f'<a href="{api_home}">NXRS API reference</a>'
                  f'<a href="{site_home}guide/getting-started/">User guide</a>'
                  '<button id="nxrs-api-theme" type="button" hidden>Theme</button></nav>')
    content, count = re.subn(r'(<(?:main|section)\b[^>]*\bid="main-content"[^>]*>)',
                             lambda match: match[0] + navigation, content, count=1)
    if not count:
        content, count = re.subn(r'(<main\b[^>]*>)', lambda match: match[0] + navigation,
                                 content, count=1)
    if not count:
        if re.search(r'<meta\b[^>]*http-equiv=["\']refresh["\']', content, re.I):
            return content  # Rustdoc redirects lead to a page with return navigation.
        raise ValueError(f'unsupported rustdoc page structure: {relative}')
    stylesheet = (f'<link rel="stylesheet" href="{site_home}assets/theme.css">'
                  f'<link rel="stylesheet" href="{site_home}assets/rust-api.css">')
    theme_script = f'<script src="{site_home}assets/rust-api-theme.js"></script>'
    if '</head>' not in content:
        raise ValueError(f'rustdoc page has no head: {relative}')
    content = re.sub(r'<link rel="(?:alternate )?icon"[^>]*>', '', content)
    favicon = f'<link rel="icon" type="image/svg+xml" href="{mark}">'
    return content.replace('</head>', stylesheet + favicon + theme_script + '</head>', 1)


def api_implementor_hooks(content: str, relative: str, files: dict) -> tuple[str, list[dict]]:
    """Omit rustdoc's optional empty implementation requests, preserving real lists.

    Rustdoc 1.90 emits async hooks even when no documented crate supplies an
    implementation. Its runtime does not wait for these hooks. Check the complete
    artifact, after all crates have been documented, before removing a request.
    Every other script remains subject to the ordinary link/resource checks.
    """
    omitted = []
    if (not re.fullmatch(r'trait\.[A-Za-z_][A-Za-z0-9_]*\.html', Path(relative).name)
            or '<meta name="generator" content="rustdoc">' not in content):
        return content, omitted

    def optional_hook(match):
        href = urlsplit(html.unescape(match[1]))
        target = posixpath.normpath(posixpath.join(posixpath.dirname(relative), unquote(href.path)))
        if (not (href.scheme or href.netloc or href.query or href.fragment)
                and target.startswith('trait.impl/')
                and posixpath.basename(target) == Path(relative).with_suffix('.js').name
                and target not in files):
            omitted.append(dict(page=relative, script=target))
            return ''
        return match[0]

    content = re.sub(r'<script\s+src="([^"]+)"\s+async(?:="")?\s*></script>',
                     optional_hook, content)
    return content, omitted


class Site:
    def __init__(self, root: Path, prefix: str = '/nxrs/', revision: str = 'main',
                 api_docs: Path | None = None, wearable_artifact: Path | None = None):
        self.root = root.resolve()
        self.prefix = base_path(prefix)
        if not re.fullmatch(r'[A-Za-z0-9._/-]+', revision):
            raise ValueError('invalid source revision')
        self.revision = revision
        self.config = json.loads((self.root / 'website/site.json').read_text())
        self.archived_references = {name for group in self.config.get('reference_groups', [])
                                    if group.get('archive') for name in group['pages']}
        self.api_docs = api_docs
        self.wearable_artifact = wearable_artifact
        self.api_catalog = (load_catalog(self.root)
                            if (self.root / 'website/api.json').is_file() else None)
        self.api_manifest = None
        self.pages: dict[str, dict] = {}
        self.routes: dict[str, str] = {}
        self.media: dict[str, str] = {}
        self.search: list[dict] = []
        self.md = MarkdownIt('commonmark', {'html': True, 'highlight': highlight_code})
        self.md.enable(['table', 'strikethrough'])
        self.env = Environment(loader=FileSystemLoader(self.root / 'website'),
                               autoescape=select_autoescape(['html']),
                               undefined=StrictUndefined)

    def url(self, route: str = '') -> str:
        return self.prefix + quote(route.lstrip('/'), safe='/#-_.')

    def github(self, source: str, fragment: str = '') -> str:
        kind = 'tree' if (self.root / source).is_dir() else 'blob'
        return (f"{self.config['repository']}/{kind}/{quote(self.revision, safe='/')}/"
                + quote(source, safe='/') + (f'#{fragment}' if fragment else ''))

    def register(self, source: str, route: str, section: str, title: str = '',
                 description: str = '') -> None:
        if source in self.pages:
            raise ValueError(f'duplicate source: {source}')
        if route in self.routes.values():
            raise ValueError(f'duplicate route: {route}')
        file = self.root / source
        if file.is_symlink() or not file.is_file():
            raise ValueError(f'missing or linked content: {source}')
        content = file.read_text(encoding='utf-8')
        tokens = self.md.parse(content)
        first = next((tokens[i + 1] for i, t in enumerate(tokens[:-1])
                      if t.type == 'heading_open' and t.tag == 'h1'), None)
        reference_descriptions = self.config.get('reference_descriptions', {})
        self.routes[source] = route
        self.pages[source] = dict(source=source, route=route, section=section,
                                  title=title or (plain(first) if first else file.stem),
                                  description=description or reference_descriptions.get(source.removeprefix('docs/'), ''),
                                  tokens=tokens)

    def discover(self) -> None:
        for key, title, description in self.config['guides']:
            self.register(f'website/guide/{key}.md', f'guide/{key}/', 'User guide', title, description)
        if self.api_catalog:
            self.register('website/api.md', 'api/', 'Rust API reference')
        for path in sorted((self.root / 'docs').rglob('*.md')):
            if path.is_symlink():
                raise ValueError(f'linked document: {path}')
            relative = path.relative_to(self.root / 'docs').as_posix()
            self.register('docs/' + relative, 'reference/' + relative[:-3] + '/', 'Reference')
        for source, route in self.config.get('reference_sources', {}).items():
            if not re.fullmatch(r'(?:[A-Za-z0-9_-]+/)+[A-Za-z0-9_-]+\.md', source):
                raise ValueError(f'invalid repository reference: {source}')
            if not re.fullmatch(r'[a-z0-9-]+(?:/[a-z0-9-]+)*', route):
                raise ValueError(f'invalid reference route: {route}')
            self.register(source, f'reference/{route}/', 'Reference')
        for path in sorted((self.root / 'docs').rglob('*')):
            if path.suffix.lower() in MEDIA and path.is_file():
                if path.is_symlink():
                    raise ValueError(f'linked media: {path}')
                source = path.relative_to(self.root).as_posix()
                self.media[source] = 'assets/' + source
        for name in ('nxrs-logo.svg', 'nxrs-mark.svg', 'nxrs-architecture.svg'):
            if f'docs/assets/{name}' not in self.media:
                raise ValueError(f'missing approved artwork: {name}')

    def resolve(self, href: str, source: str, image: bool = False) -> str:
        parts = urlsplit(href)
        if parts.scheme or parts.netloc or not parts.path:
            return href
        path = unquote(parts.path)
        if path.startswith('/'):
            return href  # Authored site URLs are validated in the generated-site check.
        target = posixpath.normpath(posixpath.join(posixpath.dirname(source), path))
        if target == '..' or target.startswith('../'):
            raise ValueError(f'link escapes repository in {source}: {href}')
        if target in self.routes:
            output = self.url(self.routes[target])
        elif target in self.media:
            output = self.url(self.media[target])
        elif image:
            # Unpublished source images remain explicitly repository-hosted assets.
            output = (f"https://raw.githubusercontent.com/yongkyuns/nxrs/{self.revision}/"
                      + quote(target, safe='/'))
        else:
            return self.github(target) + (f'?{parts.query}' if parts.query else '') + (f'#{parts.fragment}' if parts.fragment else '')
        return output + (f'?{parts.query}' if parts.query else '') + (f'#{parts.fragment}' if parts.fragment else '')

    def rewrite_html(self, value: str, source: str) -> str:
        def attribute(match):
            key, quote_char, value = match.groups()
            value = html.unescape(value)
            if key == 'srcset' and not value.startswith('data:'):
                candidates = []
                for candidate in value.split(','):
                    fields = candidate.strip().split(maxsplit=1)
                    if fields:
                        candidates.append(self.resolve(fields[0], source, True)
                                          + (' ' + fields[1] if len(fields) > 1 else ''))
                value = ', '.join(candidates)
            else:
                value = self.resolve(value, source, key != 'href')
            return f'{key}={quote_char}{html.escape(value, quote=True)}{quote_char}'
        return re.sub(r"\b(href|src|srcset)=([\"'])([^\"']+)\2", attribute, value)

    def render(self, page: dict) -> tuple[str, list[dict]]:
        tokens = page['tokens']
        headings, texts, used = [], [], {}
        for i, token in enumerate(tokens):
            if token.type == 'heading_open':
                title = plain(tokens[i + 1])
                identifier = slug(title)
                count = used.get(identifier, 0)
                used[identifier] = count + 1
                if count:
                    identifier += f'-{count}'
                token.attrSet('id', identifier)
                level = int(token.tag[1])
                if level in (2, 3):
                    headings.append(dict(id=identifier, title=title, level=level))
            if token.type in ('fence', 'code_block'):
                texts.append(token.content)
            if token.type == 'inline':
                texts.append(plain(token))
                for child in token.children or []:
                    if child.type == 'html_inline':
                        child.content = self.rewrite_html(child.content, page['source'])
                    key = 'href' if child.type == 'link_open' else 'src' if child.type == 'image' else None
                    if key and child.attrGet(key):
                        child.attrSet(key, self.resolve(child.attrGet(key), page['source'], key == 'src'))
            if token.type in ('html_block', 'html_inline'):
                token.content = self.rewrite_html(token.content, page['source'])
        if page['source'].removeprefix('docs/') in self.archived_references:
            # Keep archived pages findable by title without ranking old implementation details.
            headings_for_search, text_for_search, search_sections = '', '', []
        else:
            headings_for_search = ' '.join(x['title'] for x in headings)
            text_for_search = ' '.join(' '.join(texts).split())
            search_sections = headings.copy()
        purpose = next((section['title'] for section in self.config.get('sections', [])
                        if page['route'] in (f'guide/{key}/' for key in section['pages'])), None)
        if purpose is None:
            purpose = next((group.get('section', 'Reference')
                            for group in self.config.get('reference_groups', [])
                            if page['source'].removeprefix('docs/') in group['pages']), page['section'])
        self.search.append(dict(title=page['title'], url=self.url(page['route']),
                                section=page['section'], purpose=purpose, description=page['description'],
                                headings=headings_for_search, headings_by_id=search_sections,
                                text=text_for_search))
        content = self.md.renderer.render(tokens, self.md.options, {})
        if page['source'] == tracker_demo.GUIDE:
            marker = '<!-- motion-tracker-demo -->'
            if content.count(marker) != 1:
                raise ValueError('the Motion Tracker guide must contain one demo marker')
            embed = self.env.get_template('tracker-demo.html').render(demo_url=self.url(tracker_demo.ROUTE))
            content = content.replace(marker, embed)
        if page['source'] == imu_demo.GUIDE:
            marker = '<!-- imu-demo -->'
            if content.count(marker) != 1:
                raise ValueError('the sensor-bus guide must contain one IMU demo marker')
            embed = self.env.get_template('imu-demo.html').render(demo_url=self.url(imu_demo.ROUTE))
            content = content.replace(marker, embed)
        if page['source'] == camera_demo.GUIDE:
            marker = '<!-- home-cam-demo -->'
            if content.count(marker) != 1:
                raise ValueError('the Home Cam guide must contain one demo marker')
            embed = self.env.get_template('camera-demo.html').render(demo_url=self.url(camera_demo.ROUTE))
            content = content.replace(marker, embed)
        if page['source'] in wearable_demo.GUIDES:
            marker = '<!-- wearable-demo -->'
            if content.count(marker) != 1:
                raise ValueError('the wearable guide must contain one demo marker')
            app = wearable_demo.GUIDES[page['source']]
            url = self.url(wearable_demo.ROUTE) + '?app=' + app
            embed = self.env.get_template('wearable-demo.html').render(
                demo_url=url, title=page['title'], microphone=app == 'voice')
            content = content.replace(marker, embed)
        if page['section'] == 'Rust API reference':
            marker = '<!-- api-catalog -->'
            if content.count(marker) != 1:
                raise ValueError('website/api.md must contain one api-catalog marker')
            catalog = self.env.get_template('api-catalog.html').render(
                groups=self.api_catalog['groups'], manifest=self.api_manifest,
                repository=self.config['repository'], url=self.url)
            content = content.replace(marker, catalog)
            headings += [dict(id='api-group-' + group['id'], title=group['title'], level=2)
                         for group in self.api_catalog['groups']]
            headings.sort(key=lambda item: content.index(f'id="{item["id"]}"'))
        return content, headings

    def build(self, output: Path) -> dict:
        if output.is_symlink():
            raise ValueError('output must not be a symlink')
        output = output.resolve()
        if output.is_relative_to(self.root) and not output.is_relative_to(self.root / 'target'):
            raise ValueError('in-repository builds must stay under target/')
        if self.api_catalog:
            if self.api_docs is None:
                raise ValueError('build the Rust API with website/build_api.py, then pass --api-docs target/rust-api')
            artifact = self.api_docs.resolve()
            if output.is_relative_to(artifact) or artifact.is_relative_to(output):
                raise ValueError('website output and Rust API artifact must not overlap')
            expected_revision = self.revision if re.fullmatch(r'[0-9a-f]{40}', self.revision) else None
            self.api_manifest = validate_artifact(self.root, self.api_docs,
                                                  expected_revision=expected_revision)
        # Only clean a previously marked website build, never a source tree.
        marker = output / '.nxrs-website'
        if output == self.root or output in self.root.parents or output == self.root / 'website' or output == self.root / 'docs':
            raise ValueError('refusing unsafe output directory')
        if output.exists() and any(output.iterdir()) and not marker.is_file():
            raise ValueError(f'refusing to clean unowned output directory: {output}')
        if output.is_symlink():
            raise ValueError('output must not be a symlink')
        if output.exists():
            shutil.rmtree(output)
        output.mkdir(parents=True)
        marker.write_text('NXRS website output\n')
        api_html_pages = 0
        omitted_hooks = []
        if self.api_manifest:
            for relative in self.api_manifest['files']:
                if relative == 'index.html':
                    continue  # The branded API catalog owns this route.
                source = self.api_docs / 'docs' / relative
                target = output / 'api' / relative
                target.parent.mkdir(parents=True, exist_ok=True)
                if source.suffix == '.html':
                    content, omitted = api_implementor_hooks(source.read_text(encoding='utf-8'),
                                                             relative, self.api_manifest['files'])
                    omitted_hooks.extend(omitted)
                    target.write_text(api_navigation(content, relative), encoding='utf-8')
                    api_html_pages += 1
                else:
                    shutil.copyfile(source, target)
        self.discover()
        demo = tracker_demo.install(self.root, output) if tracker_demo.GUIDE in self.pages else None
        imu = imu_demo.install(self.root, output) if imu_demo.GUIDE in self.pages else None
        camera = camera_demo.install(self.root, output) if camera_demo.GUIDE in self.pages else None
        wearable = wearable_demo.install(self.root, output, self.wearable_artifact) if any(page in self.pages for page in wearable_demo.GUIDES) else None
        for source, dest in self.media.items():
            target = output / dest
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(self.root / source, target)
        for path in (self.root / 'website/static').iterdir():
            if not path.is_file() or path.is_symlink():
                raise ValueError(f'unsupported static input: {path}')
            target = output / 'assets' / path.name
            target.parent.mkdir(exist_ok=True)
            shutil.copyfile(path, target)
        (output / 'assets/highlight.css').write_text(HtmlFormatter(style=CodeStyle).get_style_defs('.prose pre'))
        guides = [dict(title=title, route=f'guide/{key}/', note=note)
                  for key, title, note in self.config['guides']]
        reference_pages = sorted((page for page in self.pages.values() if page['section'] == 'Reference'),
                                 key=lambda page: page['title'].casefold())
        reference_by_name = {page['source'].removeprefix('docs/'): page for page in reference_pages}
        reference_groups = []
        grouped_names = set()
        for group in self.config.get('reference_groups', []):
            entries = [reference_by_name[name] for name in group['pages'] if name in reference_by_name]
            reference_groups.append(dict(group, entries=entries))
            grouped_names.update(group['pages'])
        remaining_references = [page for name, page in reference_by_name.items() if name not in grouped_names]
        shared = dict(config=self.config, url=self.url, guides=guides,
                      reference_groups=reference_groups, remaining_references=remaining_references,
                      revision=self.revision, logo=self.url(self.media['docs/assets/nxrs-logo.svg']),
                      mark=self.url(self.media['docs/assets/nxrs-mark.svg']),
                      has_api=bool(self.api_manifest),
                      api_search_url=self.url('api/' + self.api_catalog['packages'][0]['crate'] + '/index.html')
                      if self.api_manifest else '')
        template = self.env.get_template('layout.html')

        def emit(route: str, title: str, kind: str, content: str = '', toc=None, source=''):
            target = output / route / 'index.html'
            target.parent.mkdir(parents=True, exist_ok=True)
            related_key = self.config.get('reference_guides', {}).get(source.removeprefix('docs/'))
            related_guide = next((item for item in guides
                                  if item['route'] == f'guide/{related_key}/'), None)
            description = self.pages.get(source, {}).get('description') or self.config['description']
            target.write_text(template.render(**shared, route=route, title=title, kind=kind,
                              description=description,
                              content=content, toc=toc or [],
                              related_guide=related_guide), encoding='utf-8')

        emit('', 'Develop modular firmware in Rust', 'home')
        emit('reference/', 'Technical reference', 'reference-index')
        for page in self.pages.values():
            content, toc = self.render(page)
            kind = ('guide' if page['section'] == 'User guide' else
                    'api-index' if page['section'] == 'Rust API reference' else 'reference')
            emit(page['route'], page['title'], kind,
                 content, toc, page['source'])
        # Consolidated pages retain their old URLs without appearing in navigation or search.
        redirects = self.config.get('redirects', {})
        for old, destination in redirects.items():
            route, separator, section = destination.partition('#')
            if (not re.fullmatch(r'(?:guide|reference)/(?:[A-Za-z0-9_-]+/)+', old)
                    or old in self.routes.values() or old == 'reference/'
                    or route not in self.routes.values() or not separator
                    or not re.fullmatch(r'[A-Za-z0-9_-]+', section)):
                raise ValueError(f'invalid page redirect: {old} -> {destination}')
            target = output / old / 'index.html'
            target.parent.mkdir(parents=True, exist_ok=True)
            href = html.escape(self.url(destination), quote=True)
            script = html.escape(self.url('assets/redirect.js'), quote=True)
            target.write_text(
                '<!doctype html><html lang="en"><head><meta charset="utf-8">'
                '<meta name="robots" content="noindex">'
                f'<link rel="canonical" href="{href}">'
                f'<noscript><meta http-equiv="refresh" content="0; url={href}"></noscript>'
                '<title>Documentation moved</title></head><body><main>'
                '<h1>Documentation moved</h1>'
                f'<p><a id="destination" href="{href}">Open the consolidated page</a></p>'
                f'</main><script src="{script}"></script></body></html>',
                encoding='utf-8',
            )
        if self.api_catalog:
            for package in self.api_catalog['packages']:
                title = package['crate']
                if package['crate'] != package['package']:
                    title += ' · ' + package['package']
                self.search.append(dict(title=title,
                                        url=self.url('api/' + package['crate'] + '/index.html'),
                                        section='Rust API', headings=package['crate'],
                                        text=package['summary'] + ' ' + package['package']))
        emit('404/', 'Page not found', 'not-found')
        shutil.copyfile(output / '404/index.html', output / '404.html')
        (output / '.nojekyll').touch()
        (output / 'search.json').write_text(json.dumps(self.search, ensure_ascii=False), encoding='utf-8')
        api_routes = (['api/' + package['crate'] + '/index.html'
                       for package in self.api_catalog['packages']] if self.api_catalog else [])
        urls = [self.config['url'] + route for route in ['', 'reference/', *self.routes.values(), *api_routes]]
        (output / 'sitemap.xml').write_text('<?xml version="1.0" encoding="UTF-8"?>\n'
            '<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">'
            + ''.join(f'<url><loc>{html.escape(u)}</loc></url>' for u in urls) + '</urlset>\n')
        report = dict(revision=self.revision, guide_pages=len(guides),
                      reference_pages=sum(page['section'] == 'Reference' for page in self.pages.values()),
                      redirect_pages=len(redirects),
                      total_pages=len(self.pages)+3+api_html_pages+len(redirects), base_path=self.prefix,
                      source_sha256={source: hashlib.sha256((self.root/source).read_bytes()).hexdigest()
                                     for source in sorted(self.pages)})
        if demo:
            report['motion_tracker_demo'] = demo
        if imu:
            report['imu_demo'] = imu
        if camera:
            report['home_cam_demo'] = camera
        if wearable:
            report['wearable_demo'] = wearable
        if self.api_manifest:
            report['rust_api'] = {key: self.api_manifest[key]
                                  for key in ('revision', 'dirty', 'toolchain', 'host', 'binding', 'features')}
            report['rust_api'].update(crates=len(self.api_catalog['packages']), html_pages=api_html_pages,
                omitted_implementor_hooks=omitted_hooks,
                artifact_sha256=hashlib.sha256((self.api_docs / 'manifest.json').read_bytes()).hexdigest())
        (output / 'build-report.json').write_text(json.dumps(report, indent=2) + '\n')
        return report


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--out', type=Path, default=ROOT / 'target/website')
    parser.add_argument('--base-path', default='/nxrs/')
    parser.add_argument('--revision', default=os.environ.get('GITHUB_SHA', 'main'))
    parser.add_argument('--api-docs', type=Path, help='validated artifact from website/build_api.py')
    parser.add_argument('--wearable-artifact', type=Path, help='compiled wearable browser fixture (defaults to the Cargo target directory)')
    args = parser.parse_args()
    report = Site(ROOT, args.base_path, args.revision, args.api_docs, args.wearable_artifact).build(args.out)
    print(json.dumps(report | {'source_sha256': f"{len(report['source_sha256'])} Markdown sources"}, indent=2))


if __name__ == '__main__':
    main()
