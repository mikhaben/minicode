# Minicode

> [!WARNING]
> **Alpha software.** Minicode is under active development. Expect bugs, rough edges and breaking changes. It's for developers comfortable building from source and troubleshooting.

Minicode lets you work with coding agents on your own machines from a desktop or phone. The daemon on each machine runs the agents and owns their sessions. Pair another device to follow a session, send a prompt or answer an approval while the agent keeps working on its host.

- **Minicode** is the project and session workspace. It has native macOS and Linux desktops and an iPhone app.
- **MiniBot** (shown as **Mini** in the app) has one ongoing home chat per connected machine. It has a macOS desktop and an iOS and Android app. Its sessions are separate from Minicode's.

## Get started

1. Build and install the desktop apps from source. macOS builds target Apple silicon; Linux builds cover Minicode on x86-64 and ARM64. [Build and installation guide](DEV.md)
2. Install a supported agent CLI such as Claude Code or Codex on the machine where you want it to run, and sign in on that machine. Minicode starts the shared daemon when it connects. In MiniBot, open **Settings → Machines** and choose **Install and Start** on first setup.
3. To connect your phone, build the phone app with your own Apple or Expo account, then scan a pairing code from the desktop. [Phone build and signing guide](DEV.md#build-the-phone-apps-for-your-devices)

The daemon keeps its sessions when you close the desktop app. Agent credentials and machine settings stay on each host.

## Accounts

> [!WARNING]
> The accounts module uses each CLI's own login tokens to read usage from providers' internal, undocumented endpoints. It can claim limit resets and switch a CLI between stored logins. Providers may not allow this. Anthropic, for example, says subscription logins are meant for ordinary use of Claude Code and its own apps, and that other tools may not store or route requests through them. Using these features can break a provider's terms and put your accounts at risk. [How accounts work](docs/features/accounts.md) · [Anthropic's authentication policy](https://code.claude.com/docs/en/legal-and-compliance#authentication-and-credential-use)

## Development

See the development handbook for setup and checks, and the feature map for where behavior lives. [Development handbook](DEV.md) · [Feature map](docs/features/README.md) · [Contributing](CONTRIBUTING.md)

Report security issues privately, as the security policy describes. Minicode is available under the MIT license; bundled third-party code and assets keep their own licenses. [Security policy](SECURITY.md) · [License](LICENSE) · [Third-party notices](THIRD_PARTY_NOTICES.md)
