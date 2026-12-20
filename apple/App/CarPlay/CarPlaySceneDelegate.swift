import CarPlay

/// The CarPlay scene. Opening Noberro in CarPlay starts a conversation; the voice control template shows it.
final class CarPlaySceneDelegate: UIResponder, CPTemplateApplicationSceneDelegate {
  private var screen: CarPlayScreen?

  func templateApplicationScene(
    _ templateApplicationScene: CPTemplateApplicationScene, didConnect interfaceController: CPInterfaceController
  ) {
    let screen = CarPlayScreen(interface: interfaceController, model: AppModel.shared)
    self.screen = screen
    screen.connect()
  }

  func templateApplicationScene(
    _ templateApplicationScene: CPTemplateApplicationScene,
    didDisconnectInterfaceController interfaceController: CPInterfaceController
  ) {
    screen?.disconnect()
    screen = nil
  }
}
