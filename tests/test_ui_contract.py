"""Static contract between template, JS and CSS — hermetic, no browser.

This is the test that catches "the button exists but does nothing" and "the
overlay is visible on load" before a human does. If it fails, WIRE THE THING.
Never weaken it to make it pass.
"""
import re
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
TPL = ROOT / "templates" / "index.html"          # TODO(project): your template(s)
JS = ROOT / "static" / "app.js"                  # TODO(project): your script(s)
CSS = ROOT / "static" / "style.css"

# Skip cleanly until the project has a frontend to hold to a contract.
if not (TPL.exists() and JS.exists() and CSS.exists()):
    pytest.skip("no template/JS/CSS yet — wire the paths above when the UI exists",
                allow_module_level=True)

# ids created at runtime by JS (whitelist — keep this list honest and short)
DYNAMIC = set()


@pytest.fixture(scope="module")
def html():
    return TPL.read_text(encoding="utf-8")


@pytest.fixture(scope="module")
def js():
    return JS.read_text(encoding="utf-8")


@pytest.fixture(scope="module")
def css():
    return CSS.read_text(encoding="utf-8")


def test_hidden_display_rule_is_load_present(css):
    assert re.search(r"\[hidden\]\s*\{[^}]*display:\s*none\s*!important", css), \
        "[hidden]{display:none !important} must exist"


def test_every_js_id_exists_in_template(html, js):
    wanted = set(re.findall(r"""\$\(\s*['"]#?([\w-]+)['"]""", js)) | set(
        re.findall(r"""getElementById\(\s*['"]([\w-]+)['"]""", js))
    present = set(re.findall(r'id="([\w-]+)"', html)) | DYNAMIC
    missing = wanted - present
    assert not missing, f"app.js reaches for ids the template never defines: {sorted(missing)}"


def test_every_data_act_has_a_handler(js):
    emitted = set(re.findall(r'data-act="([\w-]+)"', js)) | set(
        re.findall(r"""dataset\.act\s*=\s*['"]([\w-]+)['"]""", js))
    handled = set(re.findall(r"""case\s+['"]([\w-]+)['"]""", js)) | set(
        re.findall(r"""act\s*===?\s*['"]([\w-]+)['"]""", js))
    orphans = emitted - handled
    assert not orphans, f"data-act with no handler (dead button): {sorted(orphans)}"


def test_overlays_ship_hidden(html):
    for m in re.finditer(r'<(section|div)\b[^>]*class="[^"]*\boverlay\b[^"]*"[^>]*>', html):
        assert "hidden" in m.group(0), f"overlay must ship hidden: {m.group(0)[:120]}"


def test_no_innerhtml_with_unescaped_user_text(js):
    """Upstream/user text must go through esc()/textContent — grep for the shape."""
    for m in re.finditer(r"\.innerHTML\s*=\s*([^;]{0,120})", js):
        expr = m.group(1)
        assert ("esc(" in expr or "template" in expr.lower() or "'" == expr.strip()[0]
                or '"' == expr.strip()[0]), f"innerHTML of unescaped value: {expr}"
