/** @type {import('@bacons/apple-targets/app.plugin').ConfigFunction} */
module.exports = (config) => ({
  type: 'widget',
  name: 'MinicodeWidgets',
  bundleIdentifier: '.widgets',
  deploymentTarget: '17.0',
  entitlements: {
    'com.apple.security.application-groups': config.ios.entitlements['com.apple.security.application-groups'],
  },
  frameworks: ['SwiftUI', 'WidgetKit', 'AppIntents'],
  images: {
    minicodeIcon: '../../assets/icon.png',
    providerClaude: './images/claude.png',
    providerCodex: './images/codex.png',
    providerOpencode: './images/opencode.png',
  },
});
