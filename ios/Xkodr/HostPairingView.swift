import SwiftUI
import UniformTypeIdentifiers

struct HostPairingView: View {
    let paired: (URL) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var invitation = ""
    @State private var failure: String?
    @State private var working = false
    @State private var step = 0
    @State private var verified = false
    @State private var pairedURL: URL?
    @State private var importingIdentity = false
    @State private var importingKnownHosts = false
    @State private var privateKey: Data?
    @State private var privateKeyName: String?
    @State private var knownHosts: String?
    @State private var knownHostsName: String?
    @State private var sshPassphrase = ""
    @State private var sshPassword = ""

    private var preview: HostInvitation? { try? HostInvitation(invitation) }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Pair a host").font(.title2.bold())
            Text(pairedURL == nil ? "Step \(step + 1) of 3" : "Pairing complete")
                .font(.subheadline).foregroundStyle(.secondary)
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    if let pairedURL {
                        Label("This device is paired", systemImage: "checkmark.shield")
                            .font(.headline)
                        Text(HostDevicePairing.origin(pairedURL)).textSelection(.enabled)
                        Text("On this device: connect to the host. No account login or certificate profile is needed.")
                    } else if step == 0 {
                        Text("Pair each remote host over your local network, through the sendnix bridge, or over an SSH tunnel.")
                        Label("On a trusted Mac connected to the host", systemImage: "desktopcomputer")
                            .font(.headline)
                        Text("In Xkodr, open the host using This Mac or an existing pairing. Choose File → Pair Device… and create an invitation.")
                        Text("If you only have terminal access to the host, run this command there:")
                        Text("xkodr-remote-agentd device-pairing invite")
                            .font(.system(.callout, design: .monospaced)).textSelection(.enabled)
                        Text("For a direct local-network host, use host-gui pair-device instead of device-pairing invite.")
                        Text("For first-time setup, use Pair Device on a trusted Mac to check for an unused sendnix bridge port, then run device-pairing setup on the host to start its built-in app-server connector over HTTPS. Each public port serves one host; all devices pairing with that host share it.")
                        Label("Then return to this device", systemImage: "iphone.and.arrow.forward")
                            .font(.headline)
                        Text("Transfer the invitation directly using AirDrop or another trusted channel. Never get it from sendnix or the bridge.")
                    } else if step == 1 {
                        Label("On this device: paste the invitation", systemImage: "doc.on.clipboard")
                            .font(.headline)
                        Text("On the trusted Mac, use Copy invitation or Share. Each invitation works once and expires after 10 minutes.")
                        SecureField("Pairing invitation", text: $invitation)
                            .textFieldStyle(.roundedBorder)
                            .accessibilityIdentifier("pairingInvitation")
                            .onChange(of: invitation) { _, _ in failure = nil; verified = false }
                        if !invitation.isEmpty && preview == nil {
                            Text("This is not a valid invitation. Copy the complete invitation from the trusted host.")
                                .font(.callout).foregroundStyle(.red)
                        }
                    } else if let preview {
                        Label("Compare both devices", systemImage: "checkmark.shield")
                            .font(.headline)
                        Text("Check that this host address and certificate fingerprint match those shown on the trusted Mac, or printed beside the invitation in the host terminal.")
                        Text(preview.origin).font(.headline).textSelection(.enabled)
                        if let ssh = preview.ssh {
                            Text("SSH target").font(.caption).foregroundStyle(.secondary)
                            Text("\(ssh.destination) · port \(ssh.port)")
                                .font(.system(.callout, design: .monospaced)).textSelection(.enabled)
                            Text("Forward \(ssh.forwardHost):\(ssh.forwardPort)")
                                .font(.system(.callout, design: .monospaced)).textSelection(.enabled)
                            if ssh.hostKey != nil {
                                SecureField("SSH password (used once)", text: $sshPassword)
                                    .textFieldStyle(.roundedBorder)
                                Text("This device creates a new passwordless SSH key, installs it on the host limited to this tunnel, and saves it only in its Keychain. The password is not stored. The host key comes from the invitation.")
                                    .font(.callout).foregroundStyle(.secondary)
                            } else {
                                Button(privateKeyName ?? "Choose SSH private key", systemImage: "key") {
                                    importingIdentity = true
                                }
                                Button(knownHostsName ?? "Choose known_hosts file", systemImage: "checkmark.shield") {
                                    importingKnownHosts = true
                                }
                                SecureField("SSH key passphrase (if needed)", text: $sshPassphrase)
                                    .textFieldStyle(.roundedBorder)
                                Text("The SSH key is saved only in this device’s Keychain. Host-key checking uses the matching entry from known_hosts.")
                                    .font(.callout).foregroundStyle(.secondary)
                            }
                        }
                        Text("Host certificate · SHA-256").font(.caption).foregroundStyle(.secondary)
                        Text(preview.fingerprint).font(.system(.caption, design: .monospaced))
                            .textSelection(.enabled)
                        Toggle("I verified the host address and fingerprint", isOn: $verified)
                        Text("Pair creates a private key in this device’s Keychain. The key is not sent to the host or bridge.")
                            .font(.callout).foregroundStyle(.secondary)
                    }
                    if let failure {
                        Text(failure).foregroundStyle(.red).font(.callout)
                        Text("Check that the host is reachable, the SSH key and known_hosts entry are correct, and any bridge connector is running. If the invitation expired or was already used, create another on the trusted host and paste it here.")
                            .font(.callout)
                    }
                }.frame(maxWidth: .infinity, alignment: .leading)
            }
            HStack {
                if pairedURL == nil {
                    Button("Cancel") { invitation = ""; dismiss() }.disabled(working)
                    if step > 0 {
                        Button("Back") { step -= 1; verified = false; failure = nil }.disabled(working)
                    }
                }
                Spacer()
                if let pairedURL {
                    Button("Connect to host") { dismiss(); paired(pairedURL) }
                        .buttonStyle(.borderedProminent)
                } else if step < 2 {
                    Button(step == 0 ? "I have an invitation" : "Verify host") { step += 1 }
                        .buttonStyle(.borderedProminent)
                        .disabled(step == 1 && preview == nil)
                } else {
                    if working { ProgressView().controlSize(.small).accessibilityLabel("Pairing") }
                    Button("Pair this device") {
                        guard let preview else { return }
                        working = true
                        failure = nil
                        Task { @MainActor in
                            do {
                                #if os(macOS)
                                let name = Host.current().localizedName ?? "macOS"
                                #else
                                let name = UIDevice.current.name
                                #endif
                                let credentials: SSHCredentials?
                                if let ssh = preview.ssh, ssh.hostKey != nil {
                                    credentials = try await SSHKeyProvisioner.provision(
                                        settings: ssh, password: sshPassword
                                    )
                                    sshPassword = ""
                                } else if let ssh = preview.ssh {
                                    guard let privateKey, let knownHosts else {
                                        throw pairingError("Choose your SSH private key and known_hosts file.")
                                    }
                                    credentials = SSHCredentials(
                                        privateKey: privateKey,
                                        hostKey: try Self.knownHostKey(knownHosts, settings: ssh),
                                        passphrase: sshPassphrase
                                    )
                                } else {
                                    credentials = nil
                                }
                                pairedURL = try await HostDevicePairing.pair(
                                    preview, name: name, sshCredentials: credentials
                                )
                                invitation = ""
                            } catch {
                                failure = error.localizedDescription
                            }
                            working = false
                        }
                    }
                    .buttonStyle(.borderedProminent)
                    .disabled(!verified || working || (preview?.route == .ssh && (
                        preview?.ssh?.hostKey != nil ? sshPassword.isEmpty : (privateKey == nil || knownHosts == nil)
                    )))
                }
            }
        }
        .fileImporter(isPresented: $importingIdentity, allowedContentTypes: [.data]) { result in
            do {
                let url = try result.get()
                privateKey = try Self.readSecureFile(url, limit: 1_048_576)
                privateKeyName = url.lastPathComponent
                failure = nil
            } catch { failure = error.localizedDescription }
        }
        .fileImporter(isPresented: $importingKnownHosts, allowedContentTypes: [.plainText]) { result in
            do {
                let url = try result.get()
                let data = try Self.readSecureFile(url, limit: 1_048_576)
                guard let text = String(data: data, encoding: .utf8) else {
                    throw pairingError("known_hosts must be a UTF-8 text file.")
                }
                knownHosts = text
                knownHostsName = url.lastPathComponent
                failure = nil
            } catch { failure = error.localizedDescription }
        }
        .padding(24)
        .frame(idealWidth: 520, idealHeight: 520)
        .interactiveDismissDisabled(working || pairedURL != nil)
    }

    private static func readSecureFile(_ url: URL, limit: Int) throws -> Data {
        let accessed = url.startAccessingSecurityScopedResource()
        defer { if accessed { url.stopAccessingSecurityScopedResource() } }
        let data = try Data(contentsOf: url)
        guard data.count <= limit else { throw pairingError("The selected file is too large.") }
        return data
    }

    private static func knownHostKey(_ text: String, settings: SSHForwardSettings) throws -> String {
        let authority = settings.port == 22 ? settings.host : "[\(settings.host)]:\(settings.port)"
        for line in text.split(whereSeparator: \.isNewline) {
            let fields = line.split(whereSeparator: \.isWhitespace)
            guard fields.count >= 3, !fields[0].hasPrefix("#"), !fields[0].hasPrefix("@") else { continue }
            let hosts = fields[0].split(separator: ",")
            guard hosts.contains(where: { $0 == authority || (settings.port == 22 && $0 == "[\(settings.host)]:22") }),
                  fields[1] == "ssh-ed25519", settings.serverHostKeyAlgorithms.contains("ssh-ed25519")
            else { continue }
            guard Data(base64Encoded: String(fields[2])) != nil else { continue }
            return "\(fields[1]) \(fields[2])"
        }
        throw pairingError("No matching SSH host key was found in the selected known_hosts file.")
    }
}
