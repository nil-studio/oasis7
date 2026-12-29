#!/usr/bin/env python3
"""Static HTML hygiene gate across all site/**/*.html pages.

Strips <script> and <style> content, scans all visible HTML text nodes and
element attributes, and blocks raw Markdown backticks (`...`) with zero
exemptions.
"""
from __future__ import annotations

import argparse
from html.parser import HTMLParser
from pathlib import Path
import sys

DEFAULT_MIN_HTML_FILES = 39
SKIP_CONTENT_TAGS = frozenset({"script", "style"})
VOID_TAGS = frozenset(
    {
        "area",
        "base",
        "br",
        "col",
        "embed",
        "hr",
        "img",
        "input",
        "link",
        "meta",
        "param",
        "source",
        "track",
        "wbr",
    }
)


class SiteHtmlBacktickParser(HTMLParser):
    def __init__(self, rel_path: str) -> None:
        super().__init__(convert_charrefs=True)
        self.rel_path = rel_path
        self.skip_stack: list[str] = []
        self.violations: list[str] = []

    def _format_snippet(self, value: str) -> str:
        collapsed = " ".join(value.split())
        if len(collapsed) > 96:
            idx = collapsed.find("`")
            start = max(0, idx - 32)
            end = min(len(collapsed), start + 96)
            collapsed = ("..." if start > 0 else "") + collapsed[start:end] + ("..." if end < len(collapsed) else "")
        return collapsed

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        lower_tag = tag.lower()
        if lower_tag in SKIP_CONTENT_TAGS:
            if lower_tag not in VOID_TAGS:
                self.skip_stack.append(lower_tag)
            return
        if self.skip_stack:
            return
        line, col = self.getpos()
        for attr_name, attr_val in attrs:
            if attr_val and "`" in attr_val:
                snippet = self._format_snippet(attr_val)
                self.violations.append(
                    f"{self.rel_path}:{line}:{col + 1}: raw Markdown backtick in <{lower_tag}> attribute '{attr_name}': {snippet!r}"
                )

    def handle_startendtag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        lower_tag = tag.lower()
        if lower_tag in SKIP_CONTENT_TAGS or self.skip_stack:
            return
        line, col = self.getpos()
        for attr_name, attr_val in attrs:
            if attr_val and "`" in attr_val:
                snippet = self._format_snippet(attr_val)
                self.violations.append(
                    f"{self.rel_path}:{line}:{col + 1}: raw Markdown backtick in <{lower_tag}/> attribute '{attr_name}': {snippet!r}"
                )

    def handle_endtag(self, tag: str) -> None:
        lower_tag = tag.lower()
        if lower_tag in SKIP_CONTENT_TAGS and self.skip_stack:
            for idx in range(len(self.skip_stack) - 1, -1, -1):
                if self.skip_stack[idx] == lower_tag:
                    del self.skip_stack[idx:]
                    break

    def handle_data(self, data: str) -> None:
        if self.skip_stack or "`" not in data:
            return
        base_line, base_col = self.getpos()
        lines = data.split("\n")
        for offset, chunk in enumerate(lines):
            bt_idx = chunk.find("`")
            if bt_idx < 0:
                continue
            line_no = base_line + offset
            col_no = (base_col + bt_idx + 1) if offset == 0 else (bt_idx + 1)
            snippet = self._format_snippet(chunk)
            self.violations.append(
                f"{self.rel_path}:{line_no}:{col_no}: raw Markdown backtick in visible HTML text: {snippet!r}"
            )


def check_site_html_hygiene(
    site_root: Path,
    *,
    min_html_files: int = DEFAULT_MIN_HTML_FILES,
) -> tuple[int, list[str]]:
    resolved_root = site_root.resolve()
    if not resolved_root.is_dir():
        return 0, [f"site root directory does not exist: {site_root}"]

    html_files = sorted(path for path in resolved_root.rglob("*.html") if path.is_file())
    errors: list[str] = []
    if len(html_files) < min_html_files:
        errors.append(
            f"expected at least {min_html_files} HTML files under {site_root}, found {len(html_files)}"
        )

    for html_path in html_files:
        rel_path = html_path.relative_to(resolved_root).as_posix()
        parser = SiteHtmlBacktickParser(f"site/{rel_path}")
        parser.feed(html_path.read_text(encoding="utf-8"))
        parser.close()
        if parser.skip_stack:
            errors.append(
                f"site/{rel_path}: unclosed <{parser.skip_stack[-1]}> tag prevented complete visible-HTML hygiene scan"
            )
        errors.extend(parser.violations)

    return len(html_files), errors


def main(argv: list[str] | None = None) -> int:
    arg_parser = argparse.ArgumentParser(description="Audit site/**/*.html for raw Markdown backticks.")
    default_site = Path(__file__).resolve().parents[1] / "site"
    arg_parser.add_argument("--site-root", type=Path, default=default_site)
    arg_parser.add_argument("--min-html-files", type=int, default=DEFAULT_MIN_HTML_FILES)
    args = arg_parser.parse_args(argv)

    scanned_count, errors = check_site_html_hygiene(
        args.site_root,
        min_html_files=args.min_html_files,
    )
    if errors:
        for err in errors:
            print(f"error: {err}", file=sys.stderr)
        return 1

    print(f"site-html-hygiene-check: OK ({scanned_count} HTML files audited, 0 raw Markdown backticks)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
