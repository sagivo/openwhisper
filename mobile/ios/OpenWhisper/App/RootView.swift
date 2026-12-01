import SwiftUI

struct RootView: View {
    @State private var tutorialComplete = CoreBridge.shared.tutorialComplete

    var body: some View {
        Group {
            if tutorialComplete {
                TabView {
                    DictateView()
                        .tabItem { Label("Dictate", systemImage: "mic.fill") }
                    ModelsView()
                        .tabItem { Label("Models", systemImage: "arrow.down.circle") }
                    SettingsView()
                        .tabItem { Label("Settings", systemImage: "gearshape") }
                }
            } else {
                OnboardingView {
                    CoreBridge.shared.tutorialComplete = true
                    tutorialComplete = true
                }
            }
        }
    }
}
