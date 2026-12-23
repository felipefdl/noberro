import NoberroKit
import UIKit
import UserNotifications

/// Installed before launch finishes so a notification tap can open Chat even on a cold launch.
final class PhoneNotifications: NSObject, UIApplicationDelegate, UNUserNotificationCenterDelegate {
  func application(
    _ application: UIApplication, didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]?
  ) -> Bool {
    UNUserNotificationCenter.current().delegate = self
    return true
  }

  nonisolated static func authorize(prompt: Bool) async throws -> Bool {
    let center = UNUserNotificationCenter.current()
    let settings = await center.notificationSettings()
    if settings.authorizationStatus == .notDetermined, prompt {
      return try await center.requestAuthorization(options: [.alert, .sound])
    }
    return settings.authorizationStatus == .authorized
  }

  /// A stale alert must not open the current computer by accident. A live call always owns the selection.
  static func destination(for deviceID: String, in computers: ComputerList, live: PairedLink.ID?) -> PairedLink? {
    var match: PairedLink?
    for link in computers.links where link.deviceID == deviceID {
      guard match == nil, live == nil || live == link.id else { return nil }
      match = link
    }
    return match
  }

  func application(_ application: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken deviceToken: Data) {
    AppModel.shared.receiveNotificationToken(deviceToken)
  }

  func application(_ application: UIApplication, didFailToRegisterForRemoteNotificationsWithError error: any Error) {
    AppModel.shared.receiveNotificationToken(nil)
  }

  nonisolated func userNotificationCenter(
    _ center: UNUserNotificationCenter, willPresent notification: UNNotification
  ) async -> UNNotificationPresentationOptions {
    // Foreground Chat receives the same summary over the shared transcript.
    []
  }

  nonisolated func userNotificationCenter(
    _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse
  ) async {
    guard response.actionIdentifier == UNNotificationDefaultActionIdentifier else { return }
    let info = response.notification.request.content.userInfo
    guard info["noberro"] as? String == "agent", let deviceID = info["device_id"] as? String else { return }
    await AppModel.shared.openAgentChat(deviceID: deviceID)
  }
}
