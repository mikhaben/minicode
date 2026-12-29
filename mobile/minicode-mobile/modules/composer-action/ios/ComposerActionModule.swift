import ExpoModulesCore
import UIKit

public final class ComposerActionModule: Module {
  public func definition() -> ModuleDefinition {
    Name("ComposerAction")

    View(ComposerActionView.self) {
      Events("onActionPress")

      Prop("disabled") { (view: ComposerActionView, disabled: Bool) in
        view.setDisabled(disabled)
      }

      Prop("hitSlopTop") { (view: ComposerActionView, value: Double) in
        view.hitSlopTop = CGFloat(value)
      }

      Prop("hitSlopRight") { (view: ComposerActionView, value: Double) in
        view.hitSlopRight = CGFloat(value)
      }

      Prop("hitSlopBottom") { (view: ComposerActionView, value: Double) in
        view.hitSlopBottom = CGFloat(value)
      }

      Prop("hitSlopLeft") { (view: ComposerActionView, value: Double) in
        view.hitSlopLeft = CGFloat(value)
      }

      Prop("pressedScale") { (view: ComposerActionView, value: Double) in
        view.setPressedScale(CGFloat(value))
      }

      Prop("actionKey") { (view: ComposerActionView, value: String) in
        view.setActionKey(value)
      }
    }
  }
}

final class ComposerActionView: ExpoView {
  let onActionPress = EventDispatcher()

  var hitSlopTop: CGFloat = 0
  var hitSlopRight: CGFloat = 0
  var hitSlopBottom: CGFloat = 0
  var hitSlopLeft: CGFloat = 0

  private var disabled = false
  private var pressed = false
  private var pressedScale: CGFloat = 1
  private var actionKey = ""
  private var touchActionKey: String?
  private weak var activeTouch: UITouch?

  required init(appContext: AppContext? = nil) {
    super.init(appContext: appContext)
    isUserInteractionEnabled = true
    isMultipleTouchEnabled = false
  }

  func setDisabled(_ value: Bool) {
    disabled = value
    if value {
      activeTouch = nil
      touchActionKey = nil
      setPressed(false)
    }
  }

  func setActionKey(_ value: String) {
    guard actionKey != value else { return }
    actionKey = value
    if activeTouch != nil {
      activeTouch = nil
      touchActionKey = nil
      setPressed(false)
    }
  }

  func setPressedScale(_ value: CGFloat) {
    pressedScale = value
    applyPressedTransform()
  }

  private func applyPressedTransform() {
    transform = pressed && pressedScale != 1
      ? CGAffineTransform(scaleX: pressedScale, y: pressedScale)
      : .identity
  }

  private func expandedBounds() -> CGRect {
    if disabled {
      return bounds
    }
    return bounds.inset(by: UIEdgeInsets(
      top: -hitSlopTop,
      left: -hitSlopLeft,
      bottom: -hitSlopBottom,
      right: -hitSlopRight
    ))
  }

  private func pressRetentionBounds() -> CGRect {
    return expandedBounds().insetBy(dx: -20, dy: -20)
  }

  private func setPressed(_ next: Bool) {
    guard pressed != next else { return }
    pressed = next
    applyPressedTransform()
  }

  private func dispatchOrderedPress(for expectedKey: String) {
    DispatchQueue.main.async { [weak self] in
      guard let self, !self.disabled, self.actionKey == expectedKey else { return }
      self.onActionPress(["actionKey": expectedKey])
    }
  }

  override func point(inside point: CGPoint, with event: UIEvent?) -> Bool {
    return expandedBounds().contains(point)
  }

  override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? {
    guard !isHidden, isUserInteractionEnabled, alpha > 0.01 else { return nil }
    return self.point(inside: point, with: event) ? self : nil
  }

  override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
    super.touchesBegan(touches, with: event)
    guard !disabled, activeTouch == nil, let touch = touches.first else { return }
    activeTouch = touch
    touchActionKey = actionKey
    setPressed(true)
  }

  override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
    super.touchesMoved(touches, with: event)
    guard let touch = activeTouch, touches.contains(touch) else { return }
    setPressed(pressRetentionBounds().contains(touch.location(in: self)))
  }

  override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
    super.touchesCancelled(touches, with: event)
    guard let touch = activeTouch, touches.contains(touch) else { return }
    activeTouch = nil
    touchActionKey = nil
    setPressed(false)
  }

  override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
    super.touchesEnded(touches, with: event)
    guard let touch = activeTouch, touches.contains(touch) else { return }
    let inside = pressRetentionBounds().contains(touch.location(in: self))
    let expectedKey = touchActionKey ?? actionKey
    activeTouch = nil
    touchActionKey = nil
    setPressed(false)
    guard inside, !disabled else { return }
    dispatchOrderedPress(for: expectedKey)
  }

  override func accessibilityActivate() -> Bool {
    guard !disabled else { return false }
    dispatchOrderedPress(for: actionKey)
    return true
  }
}
