import { describe, expect, it } from "vitest";
import {
  FILE_PREVIEW_HTML_PREVIEW_BYTES,
  FILE_PREVIEW_SVG_MAX_NODES,
  FILE_PREVIEW_SVG_PREVIEW_BYTES,
  inspectHtmlForPreview,
  inspectSvgForPreview,
  parseStaticHtml,
} from "./filePreviewSafety";

describe("inspectSvgForPreview", () => {
  it("allows clean static vector SVGs including inline styles, colons in attributes, Inkscape namespaces and fragment refs", () => {
    const svg = `<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" xmlns:inkscape="http://www.inkscape.org/namespaces/inkscape" xmlns:sodipodi="http://sodipodi.sourceforge.net/DTD/sodipodi-0.dtd" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:cc="http://creativecommons.org/ns#" xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" viewBox="0 0 64 64" aria-label="Icon: badge">
      <sodipodi:namedview inkscape:document-units="px"/>
      <defs><linearGradient id="g"><stop offset="0%" stop-color="#111"/><stop offset="100%" stop-color="#eee"/></linearGradient></defs>
      <rect width="64" height="64" style="fill:#ff0000;stroke:none" title="Step 1: Frame"/>
      <rect width="32" height="32" fill="url(#g)"/>
      <use xlink:href="#g"/>
    </svg>`;
    expect(inspectSvgForPreview(svg)).toEqual({ ok: true });
  });

  it.each([
    ["script tag", '<svg viewBox="0 0 10 10"><script>alert(1)</script></svg>'],
    ["foreignObject", '<svg viewBox="0 0 10 10"><foreignObject><div>x</div></foreignObject></svg>'],
    ["anchor link", '<svg viewBox="0 0 10 10"><a href="https://example.com"><rect width="5" height="5"/></a></svg>'],
    ["remote image", '<svg viewBox="0 0 10 10"><image href="https://tracker.invalid/a.png" width="5" height="5"/></svg>'],
    ["event handler", '<svg viewBox="0 0 10 10" onload="alert(1)"><rect width="5" height="5"/></svg>'],
    ["external CSS url", '<svg viewBox="0 0 10 10"><style>rect{fill:url(https://tracker.invalid/x)}</style><rect/></svg>'],
    ["inline style external url", '<svg viewBox="0 0 10 10"><rect style="fill:url(https://tracker.invalid/x)"/></svg>'],
    ["active xmlns scheme", '<svg xmlns="http://www.w3.org/2000/svg" xmlns:evil="javascript:alert(1)" viewBox="0 0 10 10"><rect/></svg>'],
    ["CSS @import", '<svg viewBox="0 0 10 10"><style>@import "https://tracker.invalid/a.css";</style><rect/></svg>'],
    ["DTD entity", '<!DOCTYPE svg [<!ENTITY xxe SYSTEM "file:///etc/passwd">]><svg viewBox="0 0 10 10"><text>&xxe;</text></svg>'],
    ["SMIL animate", '<svg viewBox="0 0 10 10"><animate attributeName="href" to="javascript:alert(1)"/></svg>'],
    ["declaration smuggling", '<?xml <svg viewBox="0 0 9 9"><rect/></svg>'],
    ["non-svg root", '<g viewBox="0 0 10 10"><rect width="5" height="5"/></g>'],
  ])("rejects dangerous SVG (%s)", (_label, svg) => {
    const result = inspectSvgForPreview(svg);
    expect(result.ok).toBe(false);
  });

  it("enforces SVG preview byte and node limits", () => {
    const huge = `<svg viewBox="0 0 10 10">${"a".repeat(FILE_PREVIEW_SVG_PREVIEW_BYTES + 1)}</svg>`;
    expect(inspectSvgForPreview(huge)).toEqual({
      ok: false,
      reason: expect.stringContaining(`file_preview_svg_preview_bytes=${FILE_PREVIEW_SVG_PREVIEW_BYTES}`),
    });
    const manyNodes = `<svg viewBox="0 0 10 10">${"<rect/>".repeat(FILE_PREVIEW_SVG_MAX_NODES + 5)}</svg>`;
    expect(inspectSvgForPreview(manyNodes)).toEqual({
      ok: false,
      reason: expect.stringContaining(`file_preview_svg_max_nodes=${FILE_PREVIEW_SVG_MAX_NODES}`),
    });
  });
});

describe("inspectHtmlForPreview and parseStaticHtml", () => {
  it("allows clean static HTML documents with inline styles, colon attributes, XHTML xmlns and inert external links", () => {
    const html = `<!DOCTYPE html>
      <html lang="en" xmlns="http://www.w3.org/1999/xhtml">
        <head><title>Release Summary</title><style>body { color: #222; }</style></head>
        <body>
          <h1 title="Step 1: Overview" class="sm:flex gap-2">Build Report</h1>
          <p style="color: red; font-weight: bold" aria-label="Note: read me">Status: <strong>Green</strong> with <code>0</code> warnings.</p>
          <ul><li>First item</li><li>Second item</li></ul>
          <blockquote><p>Verified offline.</p></blockquote>
          <pre><code>const ok = true;</code></pre>
          <table><thead><tr><th>Check</th><th>Result</th></tr></thead><tbody><tr><td>Unit</td><td>Pass</td></tr></tbody></table>
          <hr/>
          <p><a href="#top">Back to top</a> and <a href="https://example.com/docs">Read docs</a></p>
        </body>
      </html>`;
    expect(inspectHtmlForPreview(html)).toEqual({ ok: true });
    const doc = parseStaticHtml(html);
    expect(doc.title).toBe("Release Summary");
    expect(doc.blocks.map(block => block.kind)).toEqual(["heading", "paragraph", "list", "quote", "code", "table", "rule", "paragraph"]);
    expect(doc.blocks[0]).toEqual({ kind: "heading", level: 1, runs: [{ text: "Build Report" }] });
    expect(doc.blocks[5]).toEqual({
      kind: "table",
      rows: [
        { header: true, cells: ["Check", "Result"] },
        { header: false, cells: ["Unit", "Pass"] },
      ],
    });
    expect(doc.blocks[7]).toEqual({
      kind: "paragraph",
      runs: [{ text: "Back to top and Read docs" }],
    });
  });

  it.each([
    ["script tag", "<html><body><script>alert(1)</script></body></html>"],
    ["inline handler", '<div onclick="alert(1)">hi</div>'],
    ["iframe", '<iframe src="https://example.com"></iframe>'],
    ["remote image", '<img src="https://tracker.invalid/pixel.png" />'],
    ["local image", '<img src="./secret.png" />'],
    ["ping beacon on anchor", '<a href="https://example.com" ping="https://tracker.invalid/p">Go</a>'],
    ["slash-separated javascript link", '<a/href="javascript:alert(1)">Run</a>'],
    ["app scheme handoff", '<a href="minicode://open">Open</a>'],
    ["file URI", '<a href="file:///etc/passwd">Read</a>'],
    ["javascript URI", '<a href="javascript:alert(1)">Run</a>'],
    ["meta refresh", '<meta http-equiv="refresh" content="0;url=https://evil.invalid">'],
    ["base tag", '<base href="https://evil.invalid/">'],
    ["external stylesheet", '<link rel="stylesheet" href="https://evil.invalid/a.css">'],
    ["form submission", '<form action="https://evil.invalid"><input /></form>'],
    ["CSS @import", '<style>@import url("https://evil.invalid/a.css");</style><p>hi</p>'],
    ["CSS url()", '<div style="background-image: url(https://evil.invalid/x.png)">hi</div>'],
    ["bridge reference", '<div data-x="window.ReactNativeWebView.postMessage(1)">hi</div>'],
    ["DTD entity", '<!DOCTYPE html [<!ENTITY a "b">]><html><body>&a;</body></html>'],
  ])("rejects dangerous HTML (%s)", (_label, html) => {
    const result = inspectHtmlForPreview(html);
    expect(result.ok).toBe(false);
  });

  it("enforces HTML preview byte limit", () => {
    const huge = `<p>${"x".repeat(FILE_PREVIEW_HTML_PREVIEW_BYTES + 1)}</p>`;
    expect(inspectHtmlForPreview(huge)).toEqual({
      ok: false,
      reason: expect.stringContaining(`file_preview_html_preview_bytes=${FILE_PREVIEW_HTML_PREVIEW_BYTES}`),
    });
  });
});
