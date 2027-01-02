Pod::Spec.new do |s|
  s.name           = 'MinicodeLanSocket'
  s.version        = '1.0.0'
  s.summary        = 'Certificate-pinned WebSocket for a paired machine on the local network'
  s.license        = 'MIT'
  s.author         = 'Minicode'
  s.homepage       = 'https://minicode.app'
  s.platforms      = { :ios => '16.4' }
  s.source         = { :path => '.' }
  s.static_framework = true

  s.dependency 'ExpoModulesCore'
  s.library = 'z'

  s.source_files = "**/*.{h,m,swift}"
  s.pod_target_xcconfig = { 'DEFINES_MODULE' => 'YES' }
end
