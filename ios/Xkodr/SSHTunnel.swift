@preconcurrency import Citadel
import Crypto
import Darwin
import Foundation
import NIO
import NIOPosix
import Network
import NIOSSH
import Security

struct SSHForwardSettings: Codable, Equatable {
    let destination: String
    let port: Int
    let forwardHost: String
    let forwardPort: Int
    let serverHostKeyAlgorithms: [String]
    let keepaliveInterval: Int
    let keepaliveCountMax: Int
    let hostKey: String?

    var username: String { String(destination.prefix { $0 != "@" }) }
    var host: String { String(destination.drop { $0 != "@" }.dropFirst()) }

    init(_ value: [String: Any]) throws {
        guard let destination = value["destination"] as? String,
              destination.utf8.count <= 384,
              let separator = destination.firstIndex(of: "@"),
              destination[separator...].filter({ $0 == "@" }).count == 1
        else { throw pairingError("SSH invitation requires a user@host destination.") }
        let username = destination[..<separator]
        let host = destination[destination.index(after: separator)...]
        guard !username.isEmpty, username.utf8.count <= 128,
              username.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || "._-".contains($0)) }),
              !host.isEmpty, host.utf8.count <= 253,
              host.allSatisfy({ $0.isASCII && !$0.isWhitespace && !$0.isNewline }),
              !host.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) }),
              let forwardHost = value["forwardHost"] as? String,
              forwardHost.utf8.count <= 253,
              forwardHost.allSatisfy({ $0.isASCII && !$0.isWhitespace && !$0.isNewline }),
              !forwardHost.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) })
        else { throw pairingError("Invalid SSH tunnel target.") }
        let port = value["port"] as? Int ?? 22
        let forwardPort = value["forwardPort"] as? Int
        let keepaliveInterval = value["keepaliveInterval"] as? Int ?? 30
        let keepaliveCountMax = value["keepaliveCountMax"] as? Int ?? 3
        let algorithms = value["serverHostKeyAlgorithms"] as? [String] ?? ["ssh-ed25519"]
        let hostKey = value["hostKey"] as? String
        if let hostKey, hostKey.utf8.count > 8300 || !hostKey.hasPrefix("ssh-ed25519 ") {
            throw pairingError("This invitation uses unsupported SSH settings. Use an ssh-ed25519 host key.")
        }
        guard (1...65535).contains(port), let forwardPort, (1...65535).contains(forwardPort),
              (1...300).contains(keepaliveInterval), (1...20).contains(keepaliveCountMax),
              (1...16).contains(algorithms.count),
              algorithms.contains("ssh-ed25519")
        else { throw pairingError("This invitation uses unsupported SSH settings. Use an ssh-ed25519 host key.") }
        self.destination = destination
        self.port = port
        self.forwardHost = forwardHost
        self.forwardPort = forwardPort
        self.serverHostKeyAlgorithms = algorithms
        self.keepaliveInterval = keepaliveInterval
        self.keepaliveCountMax = keepaliveCountMax
        self.hostKey = hostKey
    }

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        try self.init([
            "destination": container.decode(String.self, forKey: .destination),
            "port": container.decodeIfPresent(Int.self, forKey: .port) ?? 22,
            "forwardHost": container.decodeIfPresent(String.self, forKey: .forwardHost) ?? "127.0.0.1",
            "forwardPort": container.decode(Int.self, forKey: .forwardPort),
            "serverHostKeyAlgorithms": container.decodeIfPresent([String].self, forKey: .serverHostKeyAlgorithms) ?? ["ssh-ed25519"],
            "keepaliveInterval": container.decodeIfPresent(Int.self, forKey: .keepaliveInterval) ?? 30,
            "keepaliveCountMax": container.decodeIfPresent(Int.self, forKey: .keepaliveCountMax) ?? 3,
            "hostKey": container.decodeIfPresent(String.self, forKey: .hostKey) as Any
        ])
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(destination, forKey: .destination)
        try container.encode(port, forKey: .port)
        try container.encode(forwardHost, forKey: .forwardHost)
        try container.encode(forwardPort, forKey: .forwardPort)
        try container.encode(serverHostKeyAlgorithms, forKey: .serverHostKeyAlgorithms)
        try container.encode(keepaliveInterval, forKey: .keepaliveInterval)
        try container.encode(keepaliveCountMax, forKey: .keepaliveCountMax)
        try container.encodeIfPresent(hostKey, forKey: .hostKey)
    }

    private enum CodingKeys: String, CodingKey {
        case destination, port, forwardHost, forwardPort, serverHostKeyAlgorithms, keepaliveInterval, keepaliveCountMax, hostKey
    }
}

struct SSHCredentials {
    let privateKey: Data
    let hostKey: String
    let passphrase: String
}

/// Creates a passwordless tunnel key and installs it on the host using a one-time SSH password.
enum SSHKeyProvisioner {
    static func provision(settings: SSHForwardSettings, password: String) async throws -> SSHCredentials {
        guard let hostKey = settings.hostKey,
              let trusted = try? NIOSSHPublicKey(openSSHPublicKey: hostKey)
        else { throw pairingError("This invitation does not carry the SSH server host key.") }
        guard !password.isEmpty, password.utf8.count <= 1024 else { throw pairingError("Enter the SSH password.") }
        let key = Curve25519.Signing.PrivateKey()
        func field(_ bytes: Data) -> Data {
            var length = UInt32(bytes.count).bigEndian
            return Data(bytes: &length, count: 4) + bytes
        }
        let wire = field(Data("ssh-ed25519".utf8)) + field(key.publicKey.rawRepresentation)
        let forward = settings.forwardHost.contains(":") ? "[\(settings.forwardHost)]" : settings.forwardHost
        let line = "restrict,port-forwarding,permitopen=\"\(forward):\(settings.forwardPort)\" "
            + "ssh-ed25519 \(wire.base64EncodedString()) xkodr-tunnel"
        let command = "umask 077 && mkdir -p ~/.ssh && touch ~/.ssh/authorized_keys && "
            + "(grep -qxF '\(line)' ~/.ssh/authorized_keys || printf '%s\\n' '\(line)' >> ~/.ssh/authorized_keys)"
        let channel = try await ClientBootstrap(group: MultiThreadedEventLoopGroup.singleton)
            .connectTimeout(.seconds(30))
            .connect(host: settings.host, port: settings.port).get()
        let client = try await SSHClient.connect(
            on: channel,
            authenticationMethod: .passwordBased(username: settings.username, password: password),
            hostKeyValidator: .trustedKeys([trusted])
        )
        do {
            _ = try await client.executeCommand(command)
        } catch {
            try? await client.close()
            throw pairingError("Could not install the SSH key. Check the SSH password and server access.")
        }
        try? await client.close()
        return SSHCredentials(
            privateKey: Data(key.makeSSHRepresentation(comment: "xkodr-tunnel").utf8),
            hostKey: hostKey, passphrase: ""
        )
    }
}

private struct StoredSSHIdentity: Codable {
    let privateKey: Data
    let passphrase: String
}

@MainActor
final class SSHForwardManager {
    static let shared = SSHForwardManager()
    private let service = "org.e47.xedoc.ssh-identity"
    private var forwards: [String: SSHLocalForward] = [:]

    func importIdentity(_ data: Data, passphrase: String, tag: String) throws {
        guard data.count <= 1_048_576 else { throw pairingError("SSH private key is too large.") }
        let stored = try JSONEncoder().encode(StoredSSHIdentity(privateKey: data, passphrase: passphrase))
        var query = keyQuery(tag)
        query[kSecValueData as String] = stored
        query[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        let status = SecItemAdd(query as CFDictionary, nil)
        guard status == errSecSuccess else { throw pairingError("Could not save the SSH key in Keychain.") }
    }

    func identityData(for tag: String) throws -> Data {
        var query = keyQuery(tag)
        query[kSecReturnData as String] = true
        var result: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess,
              let data = result as? Data,
              let stored = try? JSONDecoder().decode(StoredSSHIdentity.self, from: data)
        else { throw pairingError("The saved SSH key is unavailable. Pair this host again.") }
        return stored.privateKey
    }

    func identityPassphrase(for tag: String) throws -> String {
        var query = keyQuery(tag)
        query[kSecReturnData as String] = true
        var result: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess,
              let data = result as? Data,
              let stored = try? JSONDecoder().decode(StoredSSHIdentity.self, from: data)
        else { throw pairingError("The saved SSH key is unavailable. Pair this host again.") }
        return stored.passphrase
    }

    func removeIdentity(tag: String) {
        SecItemDelete(keyQuery(tag) as CFDictionary)
    }

    func forward(for record: PairedHost) async throws -> SSHLocalForward {
        guard let settings = record.ssh, let keyTag = record.sshKeyTag,
              let hostKey = record.sshHostKey else {
            throw pairingError("SSH tunnel settings are missing. Pair this host again.")
        }
        if let current = forwards[record.origin], current.identityTag == keyTag, current.isOpen {
            return current
        }
        forwards.removeValue(forKey: record.origin)?.close()
        let credentials = SSHCredentials(
            privateKey: try identityData(for: keyTag), hostKey: hostKey,
            passphrase: try identityPassphrase(for: keyTag)
        )
        let value = try await SSHLocalForward(
            settings: settings, credentials: credentials, identityTag: keyTag, origin: record.origin
        ).start()
        forwards[record.origin] = value
        return value
    }

    func stop(origin: String) {
        forwards.removeValue(forKey: origin)?.close()
    }

    private func keyQuery(_ tag: String) -> [String: Any] {
        [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service,
         kSecAttrAccount as String: tag]
    }
}

final class SSHLocalForward {
    let identityTag: String
    private let settings: SSHForwardSettings
    private let credentials: SSHCredentials
    private let origin: String
    private let proxyUsername = UUID().uuidString
    private let proxyPassword = UUID().uuidString
    private var client: SSHClient?
    private var listener: Channel?
    private(set) var port: Int?
    var isOpen: Bool { listener?.isActive == true && client?.isConnected == true && port != nil }

    init(settings: SSHForwardSettings, credentials: SSHCredentials, identityTag: String, origin: String) {
        self.settings = settings
        self.credentials = credentials
        self.identityTag = identityTag
        self.origin = origin
    }

    func start() async throws -> SSHLocalForward {
        guard let key = try? Curve25519.Signing.PrivateKey(
            sshEd25519: credentials.privateKey,
            decryptionKey: credentials.passphrase.isEmpty ? nil : Data(credentials.passphrase.utf8)
        ), let trustedKey = try? NIOSSHPublicKey(openSSHPublicKey: credentials.hostKey)
        else { throw pairingError("Use an OpenSSH Ed25519 key and a matching ed25519 known_hosts entry.") }

        let clientChannel = try await ClientBootstrap(group: MultiThreadedEventLoopGroup.singleton)
            .channelOption(ChannelOptions.socketOption(.so_keepalive), value: 1)
            .channelOption(ChannelOptions.tcpOption(NIOBSDSocket.Option(rawValue: TCP_KEEPALIVE)),
                           value: Int32(self.settings.keepaliveInterval))
            .channelOption(ChannelOptions.tcpOption(NIOBSDSocket.Option(rawValue: TCP_KEEPINTVL)),
                           value: Int32(self.settings.keepaliveInterval))
            .channelOption(ChannelOptions.tcpOption(NIOBSDSocket.Option(rawValue: TCP_KEEPCNT)),
                           value: Int32(self.settings.keepaliveCountMax))
            .connectTimeout(.seconds(30))
            .connect(host: self.settings.host, port: self.settings.port).get()
        let client = try await SSHClient.connect(
            on: clientChannel, authenticationMethod: .ed25519(username: self.settings.username, privateKey: key),
            hostKeyValidator: .trustedKeys([trustedKey])
        )
        self.client = client
        let forwardSettings = self.settings
        let forwardOrigin = self.origin
        let proxyUsername = self.proxyUsername
        let proxyPassword = self.proxyPassword
        let listener = try await ServerBootstrap(group: client.eventLoop)
            .serverChannelOption(ChannelOptions.socketOption(.so_reuseaddr), value: 1)
            .childChannelInitializer { local in
                return local.pipeline.addHandler(SSHConnectProxyHandler(
                    client: client, settings: forwardSettings, origin: forwardOrigin,
                    username: proxyUsername, password: proxyPassword
                ))
            }
            .bind(host: "127.0.0.1", port: 0).get()
        guard let port = listener.localAddress?.port else {
            try await client.close()
            throw pairingError("Could not start the local SSH tunnel.")
        }
        self.listener = listener
        self.port = port
        return self
    }

    func proxyConfiguration(for host: String) throws -> ProxyConfiguration {
        guard let port, let proxyPort = NWEndpoint.Port(rawValue: UInt16(port)) else {
            throw pairingError("The SSH tunnel is unavailable.")
        }
        var proxy = ProxyConfiguration(httpCONNECTProxy: .hostPort(host: .ipv4(.loopback), port: proxyPort))
        proxy.matchDomains = [host]
        proxy.applyCredential(username: proxyUsername, password: proxyPassword)
        return proxy
    }

    func close() {
        listener?.close(promise: nil)
        listener = nil
        if let client { Task { try? await client.close() } }
        client = nil
    }
}

private final class SSHConnectProxyHandler: ChannelInboundHandler, RemovableChannelHandler, @unchecked Sendable {
    typealias InboundIn = ByteBuffer
    typealias OutboundOut = ByteBuffer
    private let client: SSHClient
    private let settings: SSHForwardSettings
    private let authority: String
    private let username: String
    private let password: String
    private var request = Data()
    private var pendingData = Data()
    private var connecting = false

    init(client: SSHClient, settings: SSHForwardSettings, origin: String, username: String, password: String) {
        self.client = client
        self.settings = settings
        self.username = username
        self.password = password
        let url = URL(string: origin)!
        authority = "\(url.host!):\(url.port ?? 443)"
    }

    func channelRead(context: ChannelHandlerContext, data: NIOAny) {
        let buffer = unwrapInboundIn(data)
        if connecting {
            pendingData.append(contentsOf: buffer.readableBytesView)
            guard pendingData.count <= 1_048_576 else { context.close(promise: nil); return }
            return
        }
        request.append(contentsOf: buffer.readableBytesView)
        guard request.count <= 4096 else {
            reject(context, status: "400 Bad Request")
            return
        }
        guard let end = request.range(of: Data("\r\n\r\n".utf8)) else { return }
        let header = String(decoding: request[..<end.lowerBound], as: UTF8.self)
        let lines = header.components(separatedBy: "\r\n")
        guard let first = lines.first, first == "CONNECT \(authority) HTTP/1.1",
              lines.dropFirst().allSatisfy({ $0.contains(":") }) else {
            reject(context, status: "403 Forbidden")
            return
        }
        guard lines.contains(where: isAuthorizedProxyRequest) else {
            challenge(context)
            return
        }
        let trailing = Data(request[end.upperBound...])
        request.removeAll(keepingCapacity: false)
        connecting = true
        let local = context.channel
        Task {
            do {
                let remote = try await client.createDirectTCPIPChannel(
                    using: SSHChannelType.DirectTCPIP(
                        targetHost: settings.forwardHost, targetPort: settings.forwardPort,
                        originatorAddress: try SocketAddress(ipAddress: "127.0.0.1", port: 0)
                    )
                ) { $0.eventLoop.makeSucceededVoidFuture() }
                try await local.pipeline.addHandler(SSHChannelRelay(peer: remote)).get()
                try await remote.pipeline.addHandler(SSHChannelRelay(peer: local)).get()
                let buffered = try await local.eventLoop.submit {
                    let buffered = self.pendingData
                    self.pendingData.removeAll(keepingCapacity: false)
                    _ = local.pipeline.syncOperations.removeHandler(self)
                    return buffered
                }.get()
                var response = local.allocator.buffer(capacity: 39)
                response.writeString("HTTP/1.1 200 Connection Established\r\n\r\n")
                try await local.writeAndFlush(response)
                let tunneledData = trailing + buffered
                if !tunneledData.isEmpty {
                    var data = remote.allocator.buffer(capacity: tunneledData.count)
                    data.writeBytes(tunneledData)
                    try await remote.writeAndFlush(data)
                }
            } catch {
                var response = local.allocator.buffer(capacity: 32)
                response.writeString("HTTP/1.1 502 Bad Gateway\r\n\r\n")
                try? await local.writeAndFlush(response)
                local.close(promise: nil)
            }
        }
    }

    private func isAuthorizedProxyRequest(_ line: String) -> Bool {
        guard let separator = line.firstIndex(of: ":"),
              line[..<separator].caseInsensitiveCompare("Proxy-Authorization") == .orderedSame
        else { return false }
        let authorization = line[line.index(after: separator)...].trimmingCharacters(in: .whitespaces)
        guard authorization.hasPrefix("Basic ") else { return false }
        let expected = Data("\(username):\(password)".utf8).base64EncodedString()
        return String(authorization.dropFirst(6)) == expected
    }

    private func reject(_ context: ChannelHandlerContext, status: String) {
        var response = context.channel.allocator.buffer(capacity: 64)
        response.writeString("HTTP/1.1 \(status)\r\nConnection: close\r\n\r\n")
        context.writeAndFlush(wrapOutboundOut(response)).whenComplete { _ in context.close(promise: nil) }
    }

    private func challenge(_ context: ChannelHandlerContext) {
        var response = context.channel.allocator.buffer(capacity: 96)
        response.writeString(
            "HTTP/1.1 407 Proxy Authentication Required\r\n" +
                "Proxy-Authenticate: Basic realm=\"Xkodr\"\r\nConnection: close\r\n\r\n"
        )
        context.writeAndFlush(wrapOutboundOut(response)).whenComplete { _ in context.close(promise: nil) }
    }
}

private final class SSHChannelRelay: ChannelDuplexHandler, @unchecked Sendable {
    typealias InboundIn = ByteBuffer
    typealias OutboundIn = ByteBuffer
    typealias OutboundOut = ByteBuffer
    private weak var peer: Channel?

    init(peer: Channel) { self.peer = peer }

    func channelRead(context: ChannelHandlerContext, data: NIOAny) {
        guard let peer else { context.close(promise: nil); return }
        let buffer = unwrapInboundIn(data)
        peer.writeAndFlush(buffer).whenFailure { _ in
            context.close(promise: nil)
            peer.close(promise: nil)
        }
    }

    func channelInactive(context: ChannelHandlerContext) {
        peer?.close(promise: nil)
        context.fireChannelInactive()
    }

    func errorCaught(context: ChannelHandlerContext, error: Error) {
        peer?.close(promise: nil)
        context.close(promise: nil)
    }
}
