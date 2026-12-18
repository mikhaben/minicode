import UserNotifications
import WidgetKit

/**
 * Shows every alert as the daemon sent it, and first moves its session to the status the push names
 * in the widgets' snapshot, so the Home Screen widgets follow alerts while the app is closed (widgets
 * plan 2026-11-03, task 3.2).
 */
final class NotificationService: UNNotificationServiceExtension {
  override func didReceive(_ request: UNNotificationRequest, withContentHandler contentHandler: @escaping (UNNotificationContent) -> Void) {
    patchWidgets(from: request.content)
    contentHandler(request.content)
  }

  override func serviceExtensionTimeWillExpire() {}

  private func patchWidgets(from content: UNNotificationContent) {
    guard let patch = PushPatch(userInfo: content.userInfo, title: content.title),
          let defaults = UserDefaults(suiteName: widgetAppGroup),
          let stored = defaults.string(forKey: widgetSnapshotKey),
          var snapshot = WidgetSnapshot.decode(stored) else { return }
    snapshot.apply(push: patch, now: Date().timeIntervalSince1970 * 1000)
    guard let patched = snapshot.encoded(), patched != stored else { return }
    defaults.set(patched, forKey: widgetSnapshotKey)
    WidgetCenter.shared.reloadAllTimelines()
  }
}
