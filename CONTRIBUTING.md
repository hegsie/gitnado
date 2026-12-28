# Contributing to Gitnado

Thanks for helping. Code, bug reports, documentation, design and translations are all welcome.

## Before you start

- **Bugs:** search [existing issues](https://github.com/hegsie/gitnado/issues), then open a bug report.
- **Features:** check the [roadmap](ROADMAP.md), then open a feature request. For a large change, agree the approach in an issue before writing code.
- **Security problems:** report them [privately](https://github.com/hegsie/gitnado/security/advisories/new), not in a public issue.
- **Translations:** see [docs/localisation.md](docs/localisation.md).

## Set up

Install the prerequisites under [Build from Source](README.md#build-from-source), fork the repository, then run:

```bash
git clone https://github.com/YOUR_USERNAME/gitnado.git
cd gitnado
npm ci
npm run tauri:dev
```

## Make a change

1. Create a branch, for example `git checkout -b fix/clone-dialog`.
2. Follow the style of the surrounding code. The [development guidelines](.github/copilot-instructions.md) cover the architecture and naming rules.
3. Add or update tests, and update the documentation if behaviour changes.
4. Keep UI changes usable from the keyboard.
5. Use [conventional commit](https://www.conventionalcommits.org/) messages where possible, such as `fix:`, `feat:` or `docs:`.

## Check it

For frontend changes:

```bash
npm run typecheck
npm run lint
npm test
```

For Rust changes, from `src-tauri`:

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

`npm run test:e2e` runs the end-to-end tests. CI runs them too, so running them locally is optional.

## Open a pull request

Explain what changed and why, link the issue, and include a screenshot for visible changes. Small, focused pull requests are easier to review.
