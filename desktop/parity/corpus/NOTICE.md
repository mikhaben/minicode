# Third-party fixture notices

The files in this folder are test inputs for the syntax and editor checks. The apps do not include them.

[provenance.json](provenance.json) lists every fixture with what is known about where it came from and under which terms. Its `status` says how far that goes:

- `synthetic`: written for this project.
- `minicode`: this repository's own code, with the commit that holds it.
- `upstream-license`: a copy whose upstream repository or file states its license. `terms` names it, `evidence` links the statement, `scope` says why those terms reach this file, and `notices` lists the license and notice files kept in [licenses/](licenses/). For a sample taken from a documentation site, `upstream` is the file the page is built from and `obligations` names what the license asks of a copy.
- `shiki-only`: a sample from the Shiki collection that cites no other origin. The only terms known are those of the collection.
- `unresolved`: a copy that cites a web page whose terms were not checked, or whose terms are known and unsettled. `note` says which.

## Shiki samples

Most of `code/*.sample` and `editor-tokens/` started as copies of the samples in [shikijs/textmate-grammars-themes](https://github.com/shikijs/textmate-grammars-themes/tree/8f1828ebccc57930cf0adde9b35ae929584fe191/samples) at that commit. That collection is under the MIT license in [shiki.LICENSE](../../crates/syntax/shiki.LICENSE), but most of its samples name a page or project they were taken from on their last line, and that license does not settle the terms of those sources. Their own terms are recorded per file in `provenance.json`.
