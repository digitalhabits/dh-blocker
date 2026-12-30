import ManagedSettings

/// Handles the buttons on the shield. Only a pause has a second button, "Take a
/// breath"; the first one always closes the app, as it does without this extension.
@available(iOS 16.0, *)
final class ShieldActionExtension: ShieldActionDelegate {
    override func handle(action: ShieldAction, for application: ApplicationToken, completionHandler: @escaping (ShieldActionResponse) -> Void) {
        guard #available(iOS 26.5, *), action == .secondaryButtonPressed else {
            completionHandler(.close)
            return
        }
        // Saved first: iOS may end this process as soon as it has the answer.
        OpeningPauseStore.requestBreath(for: application)
        completionHandler(.openParentalControlsApp)
    }

    override func handle(action: ShieldAction, for webDomain: WebDomainToken, completionHandler: @escaping (ShieldActionResponse) -> Void) {
        completionHandler(.close)
    }

    override func handle(action: ShieldAction, for category: ActivityCategoryToken, completionHandler: @escaping (ShieldActionResponse) -> Void) {
        completionHandler(.close)
    }
}
