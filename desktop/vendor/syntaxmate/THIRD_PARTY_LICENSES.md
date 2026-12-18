# Third-party assets

Syntaxmate bundles TextMate grammars and themes from pinned upstream sources.
The machine-readable source, version, revision, SPDX identifier, and per-asset
notice records are stored in:

- [Grammar source pins](https://github.com/phongndo/syntaxmate/blob/22eff3f79583169124ca992c535294d9eac5e470/assets/grammars/SOURCE.toml)
- [Grammar license records](https://github.com/phongndo/syntaxmate/blob/22eff3f79583169124ca992c535294d9eac5e470/assets/grammars/licenses.json) and [notices](https://github.com/phongndo/syntaxmate/tree/22eff3f79583169124ca992c535294d9eac5e470/assets/grammars/licenses)
- [Theme source pins](https://github.com/phongndo/syntaxmate/blob/22eff3f79583169124ca992c535294d9eac5e470/assets/themes/SOURCE.toml) and [license records](https://github.com/phongndo/syntaxmate/blob/22eff3f79583169124ca992c535294d9eac5e470/assets/themes/licenses.json)

The embedded grammar bundle retains per-language license metadata through the
public `Catalog::licenses` API. Generated release checks must verify these
records before publication.
