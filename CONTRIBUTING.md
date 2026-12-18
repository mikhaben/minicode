# Contributing

Open a pull request from a feature branch or fork into `main`. Keep the change focused and describe what changed, why, and which checks you ran. Name any checks you could not run.

Follow the development handbook for setup and commands. Run `pnpm check` and the checks that cover your change. Backend changes use `cargo xtask check` from `backend/`. Native desktop changes use `pnpm check:native` on a Metal-capable Mac. Run the gates one at a time on a shared machine and use synthetic data. [Development handbook](DEV.md) · [Test guide](test/TESTING.md)

For a bug report, include the version, affected app and platform, steps to reproduce, and expected and actual behavior. Remove credentials, pairing links and private session data from logs. Report vulnerabilities privately. [Security policy](SECURITY.md) · [Code of conduct](CODE_OF_CONDUCT.md)
