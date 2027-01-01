import AppKit
import AVKit
import SwiftUI
import UniformTypeIdentifiers

// The menu window is transient. The app owns the player across dismissals.
@MainActor final class Playback: ObservableObject {
    let player = AVPlayer()
    @Published var title = ""
    @Published var message = ""
    @Published var external = false
    @Published var address = ""
    private var itemStatus: NSKeyValueObservation?
    private var routeStatus: NSKeyValueObservation?

    init() {
        player.allowsExternalPlayback = true
        routeStatus = player.observe(\.isExternalPlaybackActive, options: [.initial, .new]) { [weak self] p, _ in
            let value = p.isExternalPlaybackActive
            Task { @MainActor in self?.external = value }
        }
    }

    static func webURL(_ raw: String) -> URL? {
        let text = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.contains(where: { $0.isWhitespace || $0.isNewline }),
              let url = URL(string: text),
              ["http","https"].contains(url.scheme?.lowercased() ?? ""),
              url.host?.isEmpty == false, url.user == nil, url.password == nil else { return nil }
        return url
    }

    func openURL() {
        guard let url = Self.webURL(address) else {
            message = "Usa un enlace directo de vídeo HTTP o HTTPS."
            return
        }
        address = ""
        load(url)
    }

    func chooseFile() {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [.movie, .video, .mpeg4Movie, .quickTimeMovie, .audio]
        panel.allowsMultipleSelection = false
        panel.canChooseDirectories = false
        NSApp.activate(ignoringOtherApps: true)
        if panel.runModal() == .OK, let url = panel.url { load(url) }
    }

    func load(_ url: URL) {
        stop()
        title = url.isFileURL ? url.lastPathComponent : (url.host ?? "Vídeo")
        let item = AVPlayerItem(url: url)
        player.replaceCurrentItem(with: item)
        itemStatus = item.observe(\.status, options: [.new, .initial]) { [weak self] item, _ in
            guard item.status == .failed else { return }
            Task { @MainActor in
                if self?.player.currentItem === item {
                    self?.message = "No se pudo abrir el vídeo. Comprueba el enlace o el formato."
                }
            }
        }
        // Let the user choose the destination before starting playback.
    }

    func stop() {
        itemStatus = nil
        player.pause()
        player.replaceCurrentItem(with: nil)
        title = ""
        message = ""
    }
}

struct RoutePicker: NSViewRepresentable {
    let player: AVPlayer
    func makeNSView(context: Context) -> AVRoutePickerView {
        let picker = AVRoutePickerView(frame: .zero)
        picker.player = player
        picker.toolTip = "Elegir destino AirPlay"
        return picker
    }
    func updateNSView(_ picker: AVRoutePickerView, context: Context) {
        if picker.player !== player { picker.player = player }
    }
}

struct Panel: View {
    @ObservedObject var media: Playback
    @State private var mirrorHelp = false

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 8) {
                Image(nsImage: AirArco.symbol).renderingMode(.template).foregroundStyle(.mint)
                Text("AirArco").font(.title2.weight(.semibold))
                Spacer()
                Text("Vídeo").foregroundStyle(.secondary)
            }
            HStack {
                Label(media.external ? "AirPlay activo" : "Destino AirPlay", systemImage: "airplayvideo")
                Spacer()
                RoutePicker(player: media.player).frame(width: 36, height: 32)
            }
            .padding(.horizontal, 12).padding(.vertical, 6)
            .background(.white.opacity(0.09), in: RoundedRectangle(cornerRadius: 16))
            if !media.title.isEmpty {
                Text(media.title).font(.headline).lineLimit(1).truncationMode(.middle)
                VideoPlayer(player: media.player)
                    .frame(height: 170).clipShape(RoundedRectangle(cornerRadius: 14))
                HStack {
                    Button("Reproducir") { media.player.play() }
                    Button("Pausa") { media.player.pause() }
                    Spacer()
                    Button("Detener") { media.stop() }
                }
            }
            Button { media.chooseFile() } label: {
                Label("Abrir archivo", systemImage: "folder").frame(maxWidth: .infinity)
            }
            .buttonStyle(.borderedProminent).controlSize(.large).buttonBorderShape(.capsule)
            .tint(Color(red: 0.81, green: 0.88, blue: 0.9)).foregroundStyle(Color.black)
            HStack {
                TextField("Enlace directo de vídeo", text: $media.address)
                    .textFieldStyle(.plain).onSubmit { media.openURL() }
                Button { media.openURL() } label: {
                    Image(systemName: "arrow.up.circle.fill").font(.title2)
                }.buttonStyle(.plain).help("Abrir enlace")
            }
            .padding(.horizontal, 14).padding(.vertical, 9).background(.white.opacity(0.09), in: Capsule())
            if !media.message.isEmpty {
                Text(media.message).font(.callout).foregroundColor(.orange).fixedSize(horizontal: false, vertical: true)
            }
            DisclosureGroup("Duplicar pantalla", isExpanded: $mirrorHelp) {
                Text("En el Centro de control del Mac, elige Duplicar pantalla y selecciona el televisor. Confirma el código si aparece.")
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            Divider()
            HStack {
                Text("v" + (Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? ""))
                    .font(.caption).foregroundStyle(.secondary)
                Spacer()
                Button("Salir de AirArco") { media.stop(); NSApp.terminate(nil) }.buttonStyle(.plain)
            }
        }
        .padding(18).frame(width: 350)
        .background(Color(red: 0.04, green: 0.12, blue: 0.21).opacity(0.87))
        .background(.regularMaterial).preferredColorScheme(.dark)
    }
}

@main struct AirArco: App {
    @StateObject private var media = Playback()
    static let symbol: NSImage = {
        let image = NSImage(contentsOf: Bundle.main.url(forResource: "Tray", withExtension: "png")!)!
        image.size = NSSize(width: 18, height: 18)
        image.isTemplate = true
        return image
    }()

    init() {
        if CommandLine.arguments.contains("--self-test") {
            let model = Playback()
            precondition(Playback.webURL("https://example.org/movie.mp4?x=1") != nil)
            precondition(Playback.webURL("http://127.0.0.1:8888/clip.m3u8") != nil)
            for bad in ["file:///etc/hosts","//host","https://","https://a:b@host/","javascript:x"] {
                precondition(Playback.webURL(bad) == nil)
            }
            let picker = AVRoutePickerView(frame: .zero)
            picker.player = model.player
            precondition(picker.player === model.player && model.player.allowsExternalPlayback)
            model.load(Bundle.main.url(forResource: "Tray", withExtension: "png")!)
            precondition(model.player.currentItem != nil && !model.title.isEmpty)
            model.stop()
            precondition(model.player.currentItem == nil && model.title.isEmpty)
            precondition(Self.symbol.isValid)
            let panel = NSHostingView(rootView: Panel(media: model))
            precondition(panel.fittingSize.width >= 340)
            print("AirArco macOS panel, route picker, player and URL tests passed")
            exit(0)
        }
    }

    var body: some Scene {
        MenuBarExtra {
            Panel(media: media)
        } label: {
            Image(nsImage: Self.symbol).accessibilityLabel("AirArco")
        }.menuBarExtraStyle(.window)
    }
}
