#!/usr/bin/env python3
"""Exercise shared-document routing, complete rendered links, and the docs-only JS exception."""
import importlib.util
from contextlib import redirect_stderr, redirect_stdout
import io
import json
import os
from pathlib import Path
import runpy
import tempfile
import tomllib
import unittest
from unittest.mock import patch


def module(name, filename):
    spec = importlib.util.spec_from_file_location(name, Path(__file__).with_name(filename))
    loaded = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(loaded)
    return loaded


build = module('docs_build', 'build-docs.py')
rendered = module('docs_rendered', 'check-docs-site.py')
policy = module('native_policy', 'check-native.py')


class Imports(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        assets = self.root / 'docs/images'
        assets.mkdir(parents=True)
        for name in ('a.png', 'b.png', 'menu view.svg'):
            (assets / name).touch()

    def rewrite(self, target):
        return build.rewrite_target(target, 'USER_GUIDE.md', {}, {}, '/manual', self.root)

    def test_asset_links_keep_query_and_svg_fragment(self):
        self.assertEqual(self.rewrite('docs/images/a.png?v=2#view'), '/manual/images/a.png?v=2#view')

    def test_asset_links_keep_filename_escaped(self):
        self.assertEqual(self.rewrite('docs/images/menu%20view.svg'), '/manual/images/menu%20view.svg')

    def test_inline_code_example_does_not_resolve_its_sample_link(self):
        body = 'Type ``[x](#example) with a ` backtick`` beside [image](docs/images/a.png).\n'
        expected = body.replace('docs/images/a.png', '/manual/images/a.png')
        self.assertEqual(build.rewrite_links(body, self.rewrite, '/manual'), expected)

    def test_responsive_html_image_rewrites_each_url(self):
        body = '<img srcset="docs/images/a.png 1x, docs/images/b.png 2x">\n'
        self.assertEqual(build.rewrite_links(body, self.rewrite, '/manual'),
                         body.replace('docs/images/', '/manual/images/'))

    def check_source_with(self, extra):
        read = Path.read_text

        def read_with_example(path, *args, **kwargs):
            body = read(path, *args, **kwargs)
            if path.name == 'USER_GUIDE.md':
                body += extra
            return body

        errors = io.StringIO()
        with patch.object(Path, 'read_text', read_with_example), redirect_stdout(io.StringIO()), redirect_stderr(errors):
            try:
                runpy.run_path(str(Path(__file__).with_name('check-docs.py')), run_name='__main__')
            except SystemExit as error:
                return errors.getvalue() or str(error)
        return ''

    def test_source_link_check_accepts_responsive_images(self):
        self.assertEqual(self.check_source_with(
            '\n<img srcset="docs/images/terminal.png 1x, docs/images/markdown.png 2x">\n'), '')

    def test_source_link_check_ignores_markdown_and_html_examples(self):
        self.assertEqual(self.check_source_with(
            '\nUse `[example](sample-missing.md)` as syntax.\n\n'
            '```html\n<img src="sample-missing.png">\n```\n'), '')

    def test_source_link_check_counts_duplicate_headings_outside_fences(self):
        source = ('\n## Fixture heading ##\n~~~markdown\n## Fixture heading\n~~~\n'
                  '## Fixture heading\n\n[second](#fixture-heading-1)\n')
        self.assertEqual(self.check_source_with(source), '')
        self.assertIn('missing section #fixture-heading-2',
                      self.check_source_with(source + '[third](#fixture-heading-2)\n'))

    def test_source_link_check_validates_used_reference_links(self):
        error = self.check_source_with('\n[Preview][example]\n\n[example]: sample-missing.png\n')
        self.assertIn('missing sample-missing.png', error)

    def test_inline_markdown_link_with_title_remaps_its_url(self):
        body = '[preview](docs/images/a.png "Image preview")\n'
        self.assertEqual(build.rewrite_links(body, self.rewrite, '/manual'),
                         '[preview](/manual/images/a.png "Image preview")\n')

    def test_reference_syntax_inside_a_multiline_code_span_stays_literal(self):
        body = 'Example `reference:\n[item]: sample-missing.png\n` in the same paragraph.\n'
        self.assertEqual(build.rewrite_links(body, self.rewrite, '/manual'), body)

    def test_html_attribute_values_do_not_create_extra_asset_references(self):
        body = """<span title='Example: src="missing.png"'>Sample</span>\n"""
        self.assertEqual(build.rewrite_links(body, self.rewrite, '/manual'), body)

    def test_multiline_html_tag_remaps_its_asset(self):
        body = '<img\n  src="docs/images/a.png"\n  alt="Preview">\n'
        self.assertEqual(build.rewrite_links(body, self.rewrite, '/manual'),
                         body.replace('docs/images/', '/manual/images/'))

    def test_markdown_reference_definition_rewrites_the_destination(self):
        body = '[image][asset]\n\n[asset]: <docs/images/a.png> "Preview"\n'
        self.assertEqual(build.rewrite_links(body, self.rewrite, '/manual'),
                         body.replace('docs/images/a.png', '/manual/images/a.png'))

    def test_deployment_url_updates_only_the_assembled_configuration(self):
        original = (build.SITE / 'config.toml').read_bytes()
        with tempfile.TemporaryDirectory() as directory, patch.object(build, 'OUTPUT', Path(directory) / 'site'):
            with redirect_stdout(io.StringIO()):
                output = build.prepare('https://example.com/manual')
            configuration = tomllib.loads((output / 'config.toml').read_text())
            self.assertEqual(configuration['base_url'], 'https://example.com/manual/')
            self.assertEqual((build.SITE / 'config.toml').read_bytes(), original)

    def test_fences_do_not_create_sections_and_duplicates_keep_source_anchors(self):
        text = '# Guide\n\n```md\n## Not a heading\n```\n\n## Repeat\ntext\n## Repeat\nother\n'
        self.assertEqual([r[3] for r in build.headings(text)], ['guide', 'repeat', 'repeat-1'])
        with self.assertRaises(ValueError):
            build.extract(text, {'source': 'guide.md', 'heading': 'Repeat'})

    def test_extracts_nested_section_and_maps_repeated_headings(self):
        text = '# Guide\n## First\n### Details\none\n## Second\n### Details\ntwo\n### Omit\nsecret\n## Third\nthree\n'
        body, line, anchors = build.extract(text, {'source': 'guide.md', 'heading': 'Second', 'exclude': ['Omit']})
        self.assertEqual(body, '## Details\ntwo\n')
        self.assertEqual(line, 5)
        self.assertEqual(anchors, [('second', ''), ('details-1', 'details')])
        with self.assertRaises(ValueError):
            build.extract(text, {'source': 'guide.md', 'heading': 'Missing'})

    def test_cross_page_fragments_assets_and_code_examples(self):
        routes = {'USER_GUIDE.md': 'guide/_index.md', 'docs/sdk.md': 'reference/sdk.md'}
        anchors = {('USER_GUIDE.md', 'settings'): ('guide/settings.md', ''),
                   ('docs/sdk.md', 'edits'): ('reference/sdk.md', 'edits')}
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'docs/images').mkdir(parents=True)
            (root / 'docs/images/a.png').touch()
            rewrite = lambda target: build.rewrite_target(target, 'USER_GUIDE.md', routes, anchors, '/manual', root)
            text = '[settings](#settings) [API](docs/sdk.md#edits)\n<!-- docs-screenshot docs/images/a.png | view -->\n```md\n[example](#not-real)\n```\n'
            self.assertEqual(build.rewrite_links(text, rewrite, '/manual'),
                             '[settings](@/guide/settings.md) [API](@/reference/sdk.md#edits)\n{{< screenshot file="images/a.png" alt="view" >}}\n```md\n[example](#not-real)\n```\n')
            with self.assertRaises(ValueError):
                rewrite('docs/sdk.md#missing')
            self.assertEqual(rewrite('https://example.com/#anything'), 'https://example.com/#anything')


class RenderedLinks(unittest.TestCase):
    def test_fragment_checks_work_with_a_relative_public_directory(self):
        with tempfile.TemporaryDirectory() as directory:
            public = Path(directory)
            (public / 'index.html').write_text('<a href="#missing">Broken</a>')
            (public / 'search-index.js').write_text('window.searchIndex = {"documentStore":{"docs":{}}};')
            errors, _ = rendered.check(Path(os.path.relpath(public)), 'https://example.com/manual/')
            self.assertEqual(errors, ['index.html: missing fragment #missing'])

    def test_links_to_the_same_host_with_different_case_are_validated(self):
        with tempfile.TemporaryDirectory() as directory:
            public = Path(directory)
            (public / 'index.html').write_text('<a href="https://EXAMPLE.com/manual/missing">Broken</a>')
            (public / 'search-index.js').write_text('window.searchIndex = {"documentStore":{"docs":{}}};')
            errors, _ = rendered.check(public, 'https://example.com/manual/')
            self.assertEqual(errors, ['index.html: missing https://EXAMPLE.com/manual/missing'])

    def test_missing_search_index_is_reported_with_other_link_failures(self):
        with tempfile.TemporaryDirectory() as directory:
            public = Path(directory)
            (public / 'index.html').write_text('<a href="#missing">Broken</a>')
            errors, count = rendered.check(public, 'https://example.com/manual/')
            self.assertEqual(count, 1)
            self.assertEqual(errors, ['index.html: missing fragment #missing', 'Missing search-index.js'])

    def test_optional_empty_rel_attribute_does_not_break_other_rendered_links(self):
        page = rendered.Page('<link rel href="/manual/styles.css"><a href="#section">Section</a>')
        self.assertEqual(page.links, ['/manual/styles.css', '#section'])

    def test_responsive_image_validator_handles_data_urls_and_empty_candidates(self):
        page = rendered.Page('<img srcset="data:image/png;base64,AAAA 1x, /manual/b.png 2x, ">')
        self.assertEqual(page.links, ['data:image/png;base64,AAAA', '/manual/b.png'])

    def test_metadata_parser_preserves_jsonld_and_reports_malformed_data(self):
        page = rendered.Page('<meta name="robots" content="noindex, follow">'
                             '<meta property="og:image" content="https://example.com/a.png">'
                             '<script type="application/ld+json">{"@type":"WebPage","name":"A & B"}</script>')
        self.assertEqual(page.meta['robots'], 'noindex, follow')
        self.assertEqual(page.structured, [{'@type': 'WebPage', 'name': 'A & B'}])
        self.assertIn('https://example.com/a.png', page.links)
        broken = rendered.Page('<script type="application/ld+json">{broken}</script>')
        self.assertEqual(len(broken.json_errors), 1)

    def test_checks_navigation_fragments_assets_prefixes_and_search(self):
        with tempfile.TemporaryDirectory() as directory:
            public = Path(directory).resolve()
            (public / 'guide').mkdir()
            (public / 'index.html').write_text('<h1 id="home">Home</h1><a href="/manual/guide/#part">Guide</a><script src="/manual/code.js"></script>')
            (public / 'guide/index.html').write_text('<h1 id="part">Guide</h1><a href="../#home">Home</a>')
            (public / 'code.js').touch()
            docs = {'/guide/': {'title': 'Guide', 'body': 'text'}}
            (public / 'search-index.js').write_text('window.searchIndex = ' + json.dumps({'documentStore': {'docs': docs}}) + ';')
            self.assertEqual(rendered.check(public, 'https://example.com/manual/'), ([], 2))
            (public / 'guide/index.html').write_text('<h1 id="part">Guide</h1><p id="part">duplicate</p><a href="/manual/#missing">Bad</a><img src="/outside.png"><a href="/manual/gone/">Gone</a>')
            errors, _ = rendered.check(public, 'https://example.com/manual/')
            self.assertEqual(len(errors), 4)
            self.assertTrue(any('duplicate' in e for e in errors))
            self.assertTrue(any('fragment' in e for e in errors))
            self.assertTrue(any('prefix' in e for e in errors))
            self.assertTrue(any('missing /manual/gone/' in e for e in errors))


class NativePolicy(unittest.TestCase):
    def test_browser_js_exception_does_not_allow_app_frontend_or_node(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name in ['website/static/js/docs.js', 'src/app.js', 'website/package.json',
                         'website/static/js/component.ts', 'website/content/extra.js',
                         '.worktrees/other/website/static/js/docs.js', 'src/.worktrees/hidden.js']:
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.touch()
            with patch.object(policy, 'root', root):
                self.assertEqual(set(map(str, policy.scan(root))), {'src/app.js', 'website/package.json',
                                 'website/static/js/component.ts', 'website/content/extra.js',
                                 'src/.worktrees/hidden.js'})


if __name__ == '__main__':
    unittest.main()
