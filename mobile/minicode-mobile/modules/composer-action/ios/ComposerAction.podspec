Pod::Spec.new do |s|
  s.name           = 'ComposerAction'
  s.version        = '0.1.0'
  s.summary        = 'Ordered native action button for Minicode iOS composer'
  s.license        = 'MIT'
  s.author         = 'Minicode'
  s.homepage       = 'https://minicode.app'
  s.platforms      = { :ios => '16.4' }
  s.source         = { :path => '.' }
  s.static_framework = true

  s.dependency 'ExpoModulesCore'

  s.source_files = "**/*.{h,m,swift}"
  s.pod_target_xcconfig = { 'DEFINES_MODULE' => 'YES' }
end
