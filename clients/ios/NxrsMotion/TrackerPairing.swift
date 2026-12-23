import Foundation
import Security

struct TrackerPairing: Codable, Sendable {
    let key: String
    let peer: UUID
}

struct TrackerPairingStore {
    private let service: String

    init(service: String = "org.nxrs.motion.pairing") { self.service = service }

    private var query: [String: Any] { [
        kSecClass as String: kSecClassGenericPassword,
        kSecAttrService as String: service,
        kSecAttrAccount as String: "tracker",
        kSecAttrSynchronizable as String: false
    ] }

    func read() throws -> TrackerPairing? {
        var request = query
        request[kSecReturnData as String] = true
        request[kSecMatchLimit as String] = kSecMatchLimitOne
        var item: CFTypeRef?
        let status = SecItemCopyMatching(request as CFDictionary, &item)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess, let data = item as? Data else { throw StoreError.unavailable }
        return try JSONDecoder().decode(TrackerPairing.self, from: data)
    }

    func save(_ pairing: TrackerPairing) throws {
        let data = try JSONEncoder().encode(pairing)
        let changes: [String: Any] = [
            kSecValueData as String: data,
            kSecAttrAccessible as String: kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        ]
        let status = SecItemUpdate(query as CFDictionary, changes as CFDictionary)
        if status == errSecItemNotFound {
            let item = query.merging(changes) { _, new in new }
            guard SecItemAdd(item as CFDictionary, nil) == errSecSuccess else { throw StoreError.unavailable }
        } else if status != errSecSuccess {
            throw StoreError.unavailable
        }
    }

    func remove() throws {
        let status = SecItemDelete(query as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else { throw StoreError.unavailable }
    }

    enum StoreError: Error { case unavailable }
}
