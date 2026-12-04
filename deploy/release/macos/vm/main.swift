// 6529-ai-vm: the VM runner of 6529 AI on a Mac. It boots one Linux VM
// for one session with Apple's Virtualization framework, and exits when
// the VM stops. The service (crates/ai-host/src/vz.rs) starts it as the
// person's own user:
//
//   6529-ai-vm run VM.JSON     boots the VM the config describes
//   6529-ai-vm check VM.JSON   checks the config and prints what is wrong
//   6529-ai-vm self-test       checks its own config rules on test cases
//
// The config is the only request it takes. It checks every field against
// its own limits before it boots anything: this Mac's cores and memory,
// files that are where the service keeps a session's, and folders that
// only this user reaches. It gives the VM the kernel, the image read-only,
// the workspace, a console written to a file, an entropy device and a
// vsock device, and nothing else: no network device, no shared folder, no
// display, keyboard, audio or USB.
//
// Over vsock it carries two kinds of connection:
//   - the service connects to the Unix socket `vsock_socket` and writes
//     `CONNECT <port>\n`; the runner takes the agent's port alone, answers
//     `OK <port>\n` and joins the two;
//   - the guest connects to the host's `egress_port`; the runner joins
//     each such connection to the Unix socket `<vsock_socket>_<egress_port>`,
//     where the service hands it to the internet access proxy.
//
// It prints one JSON line on standard output for each event: started,
// stopped, slept, or an error. Closing its standard input stops the VM.
//
// A config that names a `state_file` makes the VM one that can sleep, on
// macOS 14 or later: it gets a machine identifier, kept in
// `machine_id_file`, and no entropy device, and the runner checks that the
// framework can save it before it boots. The line `sleep` on standard
// input then pauses the VM, saves its state to `state_file`, prints
// `{"event":"slept"}` and exits. With `restore_file` set, the runner restores
// the VM from that file and resumes it, where it would boot it.
//
// The runner runs as the same user as the service, so its checks catch a
// wrong request and are no boundary against a service someone else runs.
// Built by build.sh beside this file, and signed with the entitlement
// com.apple.security.virtualization, which the framework needs.

import Darwin
import Foundation
import Virtualization

// MARK: - The config

let configKeys: Set<String> = [
  "kernel", "command_line", "root_image", "workspace_image", "cpus", "memory_mib", "console_log",
  "vsock_socket", "agent_port", "egress_port",
]
/// Keys a config may leave out: those of a VM that can sleep.
let optionalKeys: Set<String> = ["state_file", "machine_id_file", "restore_file"]

struct VmConfig {
  var kernel: String
  var commandLine: String
  var rootImage: String
  var workspaceImage: String
  var cpus: Int
  var memoryMib: UInt64
  var consoleLog: String
  var vsockSocket: String
  var agentPort: UInt32
  var egressPort: UInt32
  /// Where a sleep saves the VM's state. Empty for a VM that doesn't
  /// sleep.
  var stateFile: String = ""
  var machineIdFile: String = ""
  /// The state a restore reads, in place of a boot. Empty for a boot.
  var restoreFile: String = ""

  var egressSocket: String { "\(vsockSocket)_\(egressPort)" }
  var sleeps: Bool { !stateFile.isEmpty }
}

/// What this Mac allows, measured once.
struct Limits {
  var maxCpus: Int
  var minMemory: UInt64
  var maxMemory: UInt64
  var uid: uid_t

  static func here() -> Limits {
    let cores = ProcessInfo.processInfo.activeProcessorCount
    let physical = ProcessInfo.processInfo.physicalMemory
    // One core and 2 GiB stay with macOS, whatever the service asks.
    let reserve: UInt64 = 2 << 30
    return Limits(
      maxCpus: max(1, min(VZVirtualMachineConfiguration.maximumAllowedCPUCount, cores - 1)),
      minMemory: VZVirtualMachineConfiguration.minimumAllowedMemorySize,
      maxMemory: min(VZVirtualMachineConfiguration.maximumAllowedMemorySize, physical > reserve ? physical - reserve : 0),
      uid: getuid())
  }
}

/// macOS takes Unix socket paths up to 103 bytes.
let maxSocketPath = 103
/// The kernel's command line on 64-bit ARM holds at most 2,048 bytes.
let maxCommandLine = 2048

/// Reads the config's JSON: every key known, every key there, each of its
/// type. Returns the config or what is wrong with it.
func parse(_ data: Data) -> (VmConfig?, [String]) {
  guard let object = try? JSONSerialization.jsonObject(with: data), let dict = object as? [String: Any] else {
    return (nil, ["the config is not a JSON object"])
  }
  var errors: [String] = []
  let keys = Set(dict.keys)
  for k in keys.subtracting(configKeys).subtracting(optionalKeys).sorted() {
    errors.append("\(k): not a field the runner takes")
  }
  for k in configKeys.subtracting(keys).sorted() { errors.append("\(k): missing") }
  func str(_ k: String) -> String {
    if let s = dict[k] as? String { return s }
    if dict[k] != nil { errors.append("\(k): not a string") }
    return ""
  }
  func num(_ k: String) -> Int64 {
    if let n = dict[k] as? NSNumber, CFGetTypeID(n) != CFBooleanGetTypeID(), n.doubleValue == Double(n.int64Value) {
      return n.int64Value
    }
    if dict[k] != nil { errors.append("\(k): not a whole number") }
    return 0
  }
  let c = VmConfig(
    kernel: str("kernel"), commandLine: str("command_line"), rootImage: str("root_image"),
    workspaceImage: str("workspace_image"), cpus: Int(clamping: num("cpus")),
    memoryMib: UInt64(clamping: num("memory_mib")), consoleLog: str("console_log"),
    vsockSocket: str("vsock_socket"), agentPort: UInt32(clamping: num("agent_port")),
    egressPort: UInt32(clamping: num("egress_port")), stateFile: str("state_file"),
    machineIdFile: str("machine_id_file"), restoreFile: str("restore_file"))
  return errors.isEmpty ? (c, []) : (nil, errors)
}

func fileInfo(_ path: String) -> stat? {
  var st = stat()
  return lstat(path, &st) == 0 ? st : nil
}

func isRegularFile(_ st: stat) -> Bool { (st.st_mode & S_IFMT) == S_IFREG }
func isDirectory(_ st: stat) -> Bool { (st.st_mode & S_IFMT) == S_IFDIR }

/// Checks a parsed config against this Mac's limits. Every rule that
/// fails is listed.
func check(_ c: VmConfig, _ limits: Limits) -> [String] {
  var errors: [String] = []
  func absolute(_ what: String, _ path: String) -> Bool {
    if !path.hasPrefix("/") || path.contains("/../") || path.hasSuffix("/..") {
      errors.append("\(what): \(path) is not an absolute path without ..")
      return false
    }
    return true
  }
  // The kernel and the image: files the user can read. The image is
  // attached read-only whatever its mode.
  for (what, path) in [("kernel", c.kernel), ("root_image", c.rootImage)] where absolute(what, path) {
    guard let st = fileInfo(path), isRegularFile(st) else {
      errors.append("\(what): \(path) is not a file")
      continue
    }
    if access(path, R_OK) != 0 { errors.append("\(what): \(path) can't be read") }
  }
  // The workspace, the console log and the sockets: in folders of this
  // user's that no one else can write to.
  let sessionDir = (c.workspaceImage as NSString).deletingLastPathComponent
  let socketDir = (c.vsockSocket as NSString).deletingLastPathComponent
  for (what, dir) in [("workspace_image", sessionDir), ("vsock_socket", socketDir)] {
    guard let st = fileInfo(dir), isDirectory(st) else {
      errors.append("\(what): its folder \(dir) is missing")
      continue
    }
    if st.st_uid != limits.uid { errors.append("\(what): its folder \(dir) belongs to another user") }
    if st.st_mode & 0o022 != 0 { errors.append("\(what): others can write to its folder \(dir)") }
  }
  if absolute("workspace_image", c.workspaceImage) {
    if let st = fileInfo(c.workspaceImage), isRegularFile(st) {
      if st.st_uid != limits.uid { errors.append("workspace_image: \(c.workspaceImage) belongs to another user") }
      if st.st_size <= 0 || st.st_size % 512 != 0 {
        errors.append("workspace_image: its size, \(st.st_size) bytes, is not a whole number of 512-byte sectors")
      }
    } else {
      errors.append("workspace_image: \(c.workspaceImage) is not a file")
    }
  }
  if absolute("console_log", c.consoleLog), (c.consoleLog as NSString).deletingLastPathComponent != sessionDir {
    errors.append("console_log: \(c.consoleLog) is not in the workspace's folder \(sessionDir)")
  }
  // A VM that sleeps keeps its state and its machine identifier beside its
  // workspace.
  if c.sleeps || !c.machineIdFile.isEmpty || !c.restoreFile.isEmpty {
    for (what, path) in [("state_file", c.stateFile), ("machine_id_file", c.machineIdFile)] {
      if path.isEmpty {
        errors.append("\(what): missing, which a VM that sleeps needs")
      } else if absolute(what, path), (path as NSString).deletingLastPathComponent != sessionDir {
        errors.append("\(what): \(path) is not in the workspace's folder \(sessionDir)")
      }
    }
  }
  if !c.restoreFile.isEmpty, absolute("restore_file", c.restoreFile) {
    if (c.restoreFile as NSString).deletingLastPathComponent != sessionDir {
      errors.append("restore_file: \(c.restoreFile) is not in the workspace's folder \(sessionDir)")
    } else if fileInfo(c.restoreFile).map(isRegularFile) != true {
      errors.append("restore_file: \(c.restoreFile) is not a file to restore from")
    }
  }
  if absolute("vsock_socket", c.vsockSocket), c.egressSocket.utf8.count > maxSocketPath {
    errors.append("vsock_socket: \(c.egressSocket) is over the \(maxSocketPath) bytes macOS takes")
  }
  if c.cpus < 1 || c.cpus > limits.maxCpus {
    errors.append("cpus: \(c.cpus) is not from 1 to \(limits.maxCpus), what this Mac leaves for VMs")
  }
  let memory = c.memoryMib << 20
  if c.memoryMib == 0 || memory < limits.minMemory || memory > limits.maxMemory {
    errors.append(
      "memory_mib: \(c.memoryMib) is not from \(limits.minMemory >> 20) to \(limits.maxMemory >> 20), what this Mac leaves for VMs"
    )
  }
  for (what, port) in [("agent_port", c.agentPort), ("egress_port", c.egressPort)] where port == 0 || port > 65535 {
    errors.append("\(what): \(port) is not a port from 1 to 65535")
  }
  if c.agentPort == c.egressPort { errors.append("egress_port: the same port as the agent's") }
  if c.commandLine.utf8.count > maxCommandLine {
    errors.append("command_line: \(c.commandLine.utf8.count) bytes, over the kernel's \(maxCommandLine)")
  }
  if c.commandLine.unicodeScalars.contains(where: { $0.value < 0x20 || $0.value > 0x7e }) {
    errors.append("command_line: holds a character that is not printable ASCII")
  }
  return errors
}

// MARK: - Output

let outLock = NSLock()

func event(_ fields: [String: String]) {
  guard let data = try? JSONSerialization.data(withJSONObject: fields, options: [.sortedKeys]) else { return }
  outLock.lock()
  FileHandle.standardOutput.write(data + Data("\n".utf8))
  outLock.unlock()
}

func note(_ text: String) {
  FileHandle.standardError.write(Data("6529-ai-vm: \(text)\n".utf8))
}

// MARK: - Sockets

func unixAddress(_ path: String) -> sockaddr_un? {
  var addr = sockaddr_un()
  addr.sun_family = sa_family_t(AF_UNIX)
  let bytes = Array(path.utf8)
  guard bytes.count < MemoryLayout.size(ofValue: addr.sun_path) else { return nil }
  withUnsafeMutableBytes(of: &addr.sun_path) { raw in
    raw.copyBytes(from: bytes)
    raw[bytes.count] = 0
  }
  addr.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)
  return addr
}

func listenUnix(_ path: String) -> Int32? {
  guard var addr = unixAddress(path) else { return nil }
  unlink(path)
  let fd = socket(AF_UNIX, SOCK_STREAM, 0)
  guard fd >= 0 else { return nil }
  let bound = withUnsafePointer(to: &addr) {
    $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { bind(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) }
  }
  guard bound == 0, chmod(path, 0o600) == 0, listen(fd, 64) == 0 else {
    close(fd)
    return nil
  }
  return fd
}

func connectUnix(_ path: String) -> Int32? {
  guard var addr = unixAddress(path) else { return nil }
  let fd = socket(AF_UNIX, SOCK_STREAM, 0)
  guard fd >= 0 else { return nil }
  let done = withUnsafePointer(to: &addr) {
    $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) }
  }
  if done != 0 {
    close(fd)
    return nil
  }
  return fd
}

func writeAll(_ fd: Int32, _ bytes: [UInt8]) -> Bool {
  var at = 0
  while at < bytes.count {
    let n = bytes[at...].withUnsafeBytes { write(fd, $0.baseAddress, $0.count) }
    if n < 0 && errno == EINTR { continue }
    if n <= 0 { return false }
    at += n
  }
  return true
}

/// Reads one line of at most 64 bytes, byte by byte, so nothing after it
/// is taken.
func readLine(_ fd: Int32) -> String? {
  var line: [UInt8] = []
  var byte: UInt8 = 0
  while line.count < 64 {
    let n = read(fd, &byte, 1)
    if n < 0 && errno == EINTR { continue }
    if n != 1 { return nil }
    if byte == UInt8(ascii: "\n") { return String(decoding: line, as: UTF8.self) }
    line.append(byte)
  }
  return nil
}

/// Copies each way on a thread of its own, passes on each end of input,
/// and calls `done` once both ways are finished.
func join(_ a: Int32, _ b: Int32, done: @escaping () -> Void) {  // scrub-check: allow(at-handle): Swift's escaping attribute
  let group = DispatchGroup()
  for (from, to) in [(a, b), (b, a)] {
    group.enter()
    let t = Thread {
      var buf = [UInt8](repeating: 0, count: 64 * 1024)
      while true {
        let n = read(from, &buf, buf.count)
        if n < 0 && errno == EINTR { continue }
        if n <= 0 || !writeAll(to, Array(buf[0..<n])) { break }
      }
      shutdown(to, SHUT_WR)
      group.leave()
    }
    t.stackSize = 256 * 1024
    t.start()
  }
  group.notify(queue: .global()) {
    close(a)
    close(b)
    done()
  }
}

// MARK: - The VM

final class Runner: NSObject, VZVirtualMachineDelegate, VZVirtioSocketListenerDelegate {
  let config: VmConfig
  let queue = DispatchQueue(label: "io.6529.ai.vm")
  var vm: VZVirtualMachine!
  var listener: VZVirtioSocketListener?

  init(_ config: VmConfig) { self.config = config }

  func machineConfiguration() throws -> VZVirtualMachineConfiguration {
    let c = VZVirtualMachineConfiguration()
    let boot = VZLinuxBootLoader(kernelURL: URL(fileURLWithPath: config.kernel))
    boot.commandLine = config.commandLine
    c.bootLoader = boot
    // macOS 13 saves no VM, so there a VM that would sleep boots as any
    // other, and a sleep is refused.
    var sleeps = false
    if #available(macOS 14, *) {
      sleeps = config.sleeps
    } else if config.sleeps {
      note("this macOS saves no VM's state, so \(config.workspaceImage)'s VM can't sleep")
    }
    let platform = VZGenericPlatformConfiguration()
    if sleeps {
      // A restore needs the machine the state was saved from.
      platform.machineIdentifier = try machineIdentifier()
    }
    c.platform = platform
    c.cpuCount = config.cpus
    c.memorySize = config.memoryMib << 20
    let root = try VZDiskImageStorageDeviceAttachment(url: URL(fileURLWithPath: config.rootImage), readOnly: true)
    let workspace = try VZDiskImageStorageDeviceAttachment(
      url: URL(fileURLWithPath: config.workspaceImage), readOnly: false, cachingMode: .automatic,
      synchronizationMode: .full)
    c.storageDevices = [VZVirtioBlockDeviceConfiguration(attachment: root), VZVirtioBlockDeviceConfiguration(attachment: workspace)]
    if !FileManager.default.fileExists(atPath: config.consoleLog) {
      FileManager.default.createFile(atPath: config.consoleLog, contents: nil, attributes: [.posixPermissions: 0o600])
    }
    guard let log = FileHandle(forWritingAtPath: config.consoleLog) else {
      throw NSError(domain: "6529-ai-vm", code: 1, userInfo: [NSLocalizedDescriptionKey: "can't write \(config.consoleLog)"])
    }
    log.seekToEndOfFile()
    let console = VZVirtioConsoleDeviceSerialPortConfiguration()
    console.attachment = VZFileHandleSerialPortAttachment(fileHandleForReading: nil, fileHandleForWriting: log)
    c.serialPorts = [console]
    // A VM that sleeps has none, as Tart leaves it out of VMs it suspends;
    // its guest's randomness comes from its kernel and from the agent's
    // reseed with the host's randomness at each wake.
    c.entropyDevices = sleeps ? [] : [VZVirtioEntropyDeviceConfiguration()]
    c.socketDevices = [VZVirtioSocketDeviceConfiguration()]
    // Left empty on purpose: networkDevices, directorySharingDevices,
    // graphicsDevices, audioDevices, keyboards, pointingDevices,
    // usbControllers and consoleDevices.
    try c.validate()
    if #available(macOS 14, *), sleeps {
      try c.validateSaveRestoreSupport()
    }
    return c
  }

  /// The machine identifier of a VM that sleeps: read from its file, or
  /// made and written there at its first boot.
  func machineIdentifier() throws -> VZGenericMachineIdentifier {
    if let data = FileManager.default.contents(atPath: config.machineIdFile) {
      guard let id = VZGenericMachineIdentifier(dataRepresentation: data) else {
        throw NSError(
          domain: "6529-ai-vm", code: 3,
          userInfo: [NSLocalizedDescriptionKey: "\(config.machineIdFile) holds no machine identifier"])
      }
      return id
    }
    let id = VZGenericMachineIdentifier()
    guard FileManager.default.createFile(
      atPath: config.machineIdFile, contents: id.dataRepresentation, attributes: [.posixPermissions: 0o600])
    else {
      throw NSError(domain: "6529-ai-vm", code: 4, userInfo: [NSLocalizedDescriptionKey: "can't write \(config.machineIdFile)"])
    }
    return id
  }

  func start() {
    let machine: VZVirtualMachineConfiguration
    do {
      machine = try machineConfiguration()
    } catch {
      fail("the VM's configuration: \(error.localizedDescription)")
    }
    queue.async {
      self.vm = VZVirtualMachine(configuration: machine, queue: self.queue)
      self.vm.delegate = self
      if !self.config.restoreFile.isEmpty {
        self.restoreAndResume()
        return
      }
      self.vm.start { result in
        switch result {
        case .success:
          self.listen()
        case .failure(let error):
          self.fail("the VM didn't start: \(error.localizedDescription)")
        }
      }
    }
  }

  /// Called on the VM's queue: loads the saved state and runs the VM on
  /// from it.
  func restoreAndResume() {
    guard #available(macOS 14, *) else { fail("restoring a VM needs macOS 14 or later") }
    vm.restoreMachineStateFrom(url: URL(fileURLWithPath: config.restoreFile)) { error in
      if let error {
        self.fail("the VM's state didn't restore from \(self.config.restoreFile): \(error.localizedDescription)")
      }
      self.vm.resume { result in
        switch result {
        case .success:
          self.listen()
        case .failure(let error):
          self.fail("the restored VM didn't resume: \(error.localizedDescription)")
        }
      }
    }
  }

  /// Pauses the VM, saves its state and exits: a sleep. A save that fails
  /// resumes the VM and says why.
  func sleepNow() {
    queue.async {
      guard #available(macOS 14, *), self.config.sleeps else {
        event(["event": "error", "error": "this VM was started without a state file, so it can't sleep"])
        return
      }
      guard let vm = self.vm, vm.canPause else {
        event(["event": "error", "error": "the VM can't be paused now"])
        return
      }
      vm.pause { result in
        if case .failure(let error) = result {
          event(["event": "error", "error": "the VM didn't pause: \(error.localizedDescription)"])
          return
        }
        let url = URL(fileURLWithPath: self.config.stateFile)
        try? FileManager.default.removeItem(at: url)
        vm.saveMachineStateTo(url: url) { error in
          if let error {
            event(["event": "error", "error": "the VM's state didn't save: \(error.localizedDescription)"])
            vm.resume { _ in }
            return
          }
          event(["event": "slept"])
          self.finish(0)
        }
      }
    }
  }

  /// Called on the VM's queue once it runs.
  func listen() {
    guard let device = vm.socketDevices.first as? VZVirtioSocketDevice else { fail("the VM has no vsock device") }
    let l = VZVirtioSocketListener()
    l.delegate = self
    device.setSocketListener(l, forPort: config.egressPort)
    listener = l
    guard let fd = listenUnix(config.vsockSocket) else { fail("can't listen on \(config.vsockSocket)") }
    let t = Thread { self.acceptLoop(fd, device) }
    t.start()
    event(["event": "started"])
  }

  /// The service's connections to the guest agent.
  func acceptLoop(_ fd: Int32, _ device: VZVirtioSocketDevice) {
    while true {
      let conn = accept(fd, nil, nil)
      if conn < 0 {
        if errno == EINTR || errno == ECONNABORTED { continue }
        note("accept on \(config.vsockSocket): \(String(cString: strerror(errno)))")
        return
      }
      DispatchQueue.global().async {
        guard let line = readLine(conn), line == "CONNECT \(self.config.agentPort)" else {
          _ = writeAll(conn, Array("FAILURE\n".utf8))
          close(conn)
          return
        }
        self.queue.async {
          device.connect(toPort: self.config.agentPort) { result in
            switch result {
            case .success(let vsock):
              guard writeAll(conn, Array("OK \(self.config.agentPort)\n".utf8)) else {
                vsock.close()
                close(conn)
                return
              }
              join(conn, dup(vsock.fileDescriptor)) { vsock.close() }
            case .failure:
              _ = writeAll(conn, Array("FAILURE\n".utf8))
              close(conn)
            }
          }
        }
      }
    }
  }

  /// The guest's connections to its proxy address, each joined to the
  /// service's socket for them. A connection the service doesn't take
  /// closes.
  func listener(
    _ listener: VZVirtioSocketListener, shouldAcceptNewConnection connection: VZVirtioSocketConnection,
    from socketDevice: VZVirtioSocketDevice
  ) -> Bool {
    let guestFd = dup(connection.fileDescriptor)
    DispatchQueue.global().async {
      guard let fd = connectUnix(self.config.egressSocket) else {
        close(guestFd)
        connection.close()
        return
      }
      join(fd, guestFd) { connection.close() }
    }
    return true
  }

  func guestDidStop(_ virtualMachine: VZVirtualMachine) {
    event(["event": "stopped", "reason": "the guest powered off"])
    finish(0)
  }

  func virtualMachine(_ virtualMachine: VZVirtualMachine, didStopWithError error: Error) {
    event(["event": "stopped", "error": error.localizedDescription])
    finish(1)
  }

  /// Stops the VM at once, as pulling its power would, then exits.
  func stopNow() {
    queue.async {
      guard let vm = self.vm, vm.canStop else { self.finish(0) }
      vm.stop { _ in self.finish(0) }
    }
  }

  func fail(_ why: String) -> Never {
    event(["event": "error", "error": why])
    finish(1)
  }

  func finish(_ code: Int32) -> Never {
    unlink(config.vsockSocket)
    exit(code)
  }
}

// MARK: - Commands

func load(_ path: String) -> VmConfig {
  guard let data = FileManager.default.contents(atPath: path) else {
    event(["event": "error", "error": "can't read \(path)"])
    exit(1)
  }
  let (parsed, errors) = parse(data)
  let all = errors + (parsed.map { check($0, Limits.here()) } ?? [])
  guard let config = parsed, all.isEmpty else {
    event(["event": "error", "error": all.joined(separator: "; ")])
    exit(1)
  }
  return config
}

func run(_ path: String) -> Never {
  let config = load(path)
  let runner = Runner(config)
  signal(SIGPIPE, SIG_IGN)
  for sig in [SIGTERM, SIGINT, SIGHUP] {
    signal(sig, SIG_IGN)
    let source = DispatchSource.makeSignalSource(signal: sig, queue: .global())
    source.setEventHandler { runner.stopNow() }
    source.resume()
    signalSources.append(source)
  }
  // The service closes standard input, or ends, to stop the VM, and
  // writes the line `sleep` to put it to sleep.
  let stdinWatch = Thread {
    var buf = [UInt8](repeating: 0, count: 4096)
    var line: [UInt8] = []
    while true {
      let n = read(0, &buf, buf.count)
      if n < 0 && errno == EINTR { continue }
      if n <= 0 { break }
      for byte in buf[0..<n] {
        if byte == UInt8(ascii: "\n") {
          if String(decoding: line, as: UTF8.self) == "sleep" { runner.sleepNow() }
          line.removeAll()
        } else if line.count < 64 {
          line.append(byte)
        }
      }
    }
    runner.stopNow()
  }
  stdinWatch.start()
  runner.start()
  dispatchMain()
}

var signalSources: [DispatchSourceSignal] = []

/// The config rules on made-up configs in a temporary folder, for the
/// tests that need no VM.
func selfTest() -> Never {
  let fm = FileManager.default
  let dir = (NSTemporaryDirectory() as NSString).appendingPathComponent("6529-ai-vm-test-\(getpid())")
  let session = dir + "/session"
  let sockets = dir + "/s"
  try? fm.removeItem(atPath: dir)
  for d in [dir, session, sockets] {
    try! fm.createDirectory(atPath: d, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
  }
  fm.createFile(atPath: dir + "/Image", contents: Data("kernel".utf8))
  fm.createFile(atPath: dir + "/rootfs.ext4", contents: Data("image".utf8))
  fm.createFile(atPath: session + "/workspace.img", contents: Data(count: 4096))
  fm.createFile(atPath: session + "/odd.img", contents: Data(count: 1000))
  let limits = Limits(maxCpus: 7, minMemory: 128 << 20, maxMemory: 14 << 30, uid: getuid())
  let good: [String: Any] = [
    "kernel": dir + "/Image", "command_line": "console=hvc0 root=/dev/vda", "root_image": dir + "/rootfs.ext4",
    "workspace_image": session + "/workspace.img", "cpus": 2, "memory_mib": 2048,
    "console_log": session + "/console.log", "vsock_socket": sockets + "/v.sock", "agent_port": 6529,
    "egress_port": 3128,
  ]
  func errors(_ change: (inout [String: Any]) -> Void) -> [String] {
    var c = good
    change(&c)
    let (parsed, e) = parse(try! JSONSerialization.data(withJSONObject: c))
    return e + (parsed.map { check($0, limits) } ?? [])
  }
  let cases: [(String, (inout [String: Any]) -> Void, String?)] = [
    ("a good config", { _ in }, nil),
    ("a network device", { $0["network"] = "nat" }, "network: not a field the runner takes"),
    ("a shared folder", { $0["shared_folder"] = "/Users" }, "shared_folder: not a field the runner takes"),
    ("no kernel", { $0.removeValue(forKey: "kernel") }, "kernel: missing"),
    ("cpus as text", { $0["cpus"] = "2" }, "cpus: not a whole number"),
    ("cpus as a fraction", { $0["cpus"] = 1.5 }, "cpus: not a whole number"),
    ("too many cores", { $0["cpus"] = 8 }, "cpus: 8 is not from 1 to 7"),
    ("no cores", { $0["cpus"] = 0 }, "cpus: 0 is not from 1 to 7"),
    ("too much memory", { $0["memory_mib"] = 15 * 1024 }, "memory_mib: 15360 is not from 128 to 14336"),
    ("too little memory", { $0["memory_mib"] = 64 }, "memory_mib: 64 is not from 128"),
    ("a kernel that isn't there", { $0["kernel"] = dir + "/none" }, "kernel: \(dir)/none is not a file"),
    ("a relative image", { $0["root_image"] = "rootfs.ext4" }, "is not an absolute path"),
    ("a path that climbs", { $0["root_image"] = session + "/../rootfs.ext4" }, "is not an absolute path"),
    ("a folder for an image", { $0["root_image"] = dir }, "root_image: \(dir) is not a file"),
    ("an odd-sized workspace", { $0["workspace_image"] = session + "/odd.img" }, "not a whole number of 512-byte sectors"),
    ("a log elsewhere", { $0["console_log"] = dir + "/console.log" }, "is not in the workspace's folder"),
    ("a long socket", { $0["vsock_socket"] = sockets + "/" + String(repeating: "v", count: 100) }, "over the 103 bytes"),
    ("a socket folder that's missing", { $0["vsock_socket"] = dir + "/none/v.sock" }, "its folder \(dir)/none is missing"),
    ("one port for both", { $0["egress_port"] = 6529 }, "the same port as the agent's"),
    ("port 0", { $0["agent_port"] = 0 }, "agent_port: 0 is not a port"),
    ("a newline in the command line", { $0["command_line"] = "console=hvc0\ninit=/bin/sh" }, "not printable ASCII"),
    ("a long command line", { $0["command_line"] = String(repeating: "a", count: 2049) }, "over the kernel's 2048"),
    ("a VM that sleeps", {
      $0["state_file"] = session + "/sleep-1.vzstate"
      $0["machine_id_file"] = session + "/machine-id"
    }, nil),
    ("a state file elsewhere", {
      $0["state_file"] = dir + "/sleep-1.vzstate"
      $0["machine_id_file"] = session + "/machine-id"
    }, "state_file: \(dir)/sleep-1.vzstate is not in the workspace's folder"),
    ("a sleep with no machine identifier", { $0["state_file"] = session + "/sleep-1.vzstate" }, "machine_id_file: missing"),
    ("a restore with no state", {
      $0["state_file"] = session + "/sleep-2.vzstate"
      $0["machine_id_file"] = session + "/machine-id"
      $0["restore_file"] = session + "/sleep-1.vzstate"
    }, "restore_file: \(session)/sleep-1.vzstate is not a file to restore from"),
    ("a restore from elsewhere", {
      $0["state_file"] = session + "/sleep-2.vzstate"
      $0["machine_id_file"] = session + "/machine-id"
      $0["restore_file"] = dir + "/rootfs.ext4"
    }, "restore_file: \(dir)/rootfs.ext4 is not in the workspace's folder"),
    ("a restore file as a number", { $0["restore_file"] = 1 }, "restore_file: not a string"),
  ]
  var failed = 0
  for (name, change, want) in cases {
    let got = errors(change)
    let ok = want == nil ? got.isEmpty : got.contains { $0.contains(want!) }
    print("\(ok ? "ok  " : "FAIL") \(name)\(ok ? "" : ": got \(got)")")
    if !ok { failed += 1 }
  }
  // A folder others can write to.
  chmod(session, 0o777)
  let open = errors { _ in }
  let openOk = open.contains { $0.contains("others can write to its folder \(session)") }
  print("\(openOk ? "ok  " : "FAIL") a folder others can write to\(openOk ? "" : ": got \(open)")")
  if !openOk { failed += 1 }
  try? fm.removeItem(atPath: dir)
  print(failed == 0 ? "all \(cases.count + 1) passed" : "\(failed) of \(cases.count + 1) failed")
  exit(failed == 0 ? 0 : 1)
}

let args = CommandLine.arguments
switch args.count > 1 ? args[1] : "" {
case "run" where args.count == 3:
  run(args[2])
case "check" where args.count == 3:
  _ = load(args[2])
  print("ok")
case "self-test":
  selfTest()
default:
  note("usage: 6529-ai-vm run VM.JSON | check VM.JSON | self-test")
  exit(2)
}
