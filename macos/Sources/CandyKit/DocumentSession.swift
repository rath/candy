import AppKit

@MainActor
final class DocumentSession {
  let id = UUID()
  private let worker: DispatchQueue
  private var engine: RustDocument?
  private var loadingTransfer: CLIImport?
  private(set) var state: DocumentState?
  private(set) var image: CGImage?
  private(set) var pixels: RustImage?
  private(set) var source: URL?
  private(set) var output: URL?
  private(set) var saveSettings = SaveSettings()
  private(set) var busy = false
  private(set) var detecting = false
  private(set) var alive = true
  private(set) var generation: UInt64 = 0
  /// An edit may fail without changing the image. Keep any matching Vision
  /// result private until we know whether those pixels are still current.
  private struct PendingEdit {
    var detectedRegions: [PixelRect]?
  }
  private var pendingEdit: PendingEdit?
  var name = "Candy"
  var message = localized("Ready")
  private(set) var error: String?
  var onChange: (() -> Void)?
  var onRegions: (([PixelRect]) -> Void)?
  var dirty: Bool { state?.dirty ?? false }
  var ready: Bool { alive && engine != nil && !busy }
  var loading: Bool { busy && engine == nil }

  /// A document's engine is confined to this serial queue.
  init(
    worker: DispatchQueue = DispatchQueue(label: "me.told.candy.app.document", qos: .userInitiated)
  ) {
    self.worker = worker
  }

  func invalidate() {
    alive = false
    generation += 1
    pendingEdit = nil
    onChange = nil
    onRegions = nil
    busy = false
    detecting = false
    loadingTransfer?.remove()
    loadingTransfer = nil
  }
  private func begin(_ status: String) {
    busy = true
    error = nil
    message = status
    onChange?()
  }
  func fail(_ failure: Error) {
    if !busy { message = detecting ? localized("Detecting text…") : localized("Ready") }
    error = failure.localizedDescription
    onChange?()
  }
  func clearError() {
    error = nil
    if state == nil && !busy { name = "Candy" }
    onChange?()
  }
  private func receive(_ rendered: RenderedDocument) {
    state = rendered.state
    image = rendered.preview.image()
    pixels = rendered.pixels
  }
  func load(_ url: URL) {
    load(url, transfer: CLIImport.recognize(url))
  }
  func load(_ url: URL, transfer: CLIImport?) {
    guard alive, !busy, engine == nil else { return }
    loadingTransfer = transfer
    source = transfer == nil ? url : nil
    name = url.lastPathComponent
    begin(localized("Opening image…"))
    worker.async { [self] in
      let result = Result {
        defer { transfer?.remove() }
        let engine = try RustDocument.open(url, imported: transfer != nil)
        return try (engine, engine.render())
      }
      DispatchQueue.main.async { [self] in
        guard alive else { return }
        busy = false
        loadingTransfer = nil
        switch result {
        case .success((let document, let rendered)):
          engine = document
          receive(rendered)
          message = localized("Image opened")
          onChange?()
        case .failure(let failure):
          // This is still an empty window, available for the next Open.
          source = nil
          fail(failure)
        }
      }
    }
  }
  func adopt(_ document: RustDocument, rendered: RenderedDocument, name: String) {
    engine = document
    self.name = name
    receive(rendered)
    message = localized("Selection opened as a new image")
    onChange?()
  }
  private func perform<T: Sendable>(
    _ work: @escaping @Sendable (RustDocument) throws -> T,
    completion: @escaping @MainActor @Sendable (Result<T, Error>) -> Void
  ) {
    guard let engine else { return }
    worker.async {
      let result = Result { try work(engine) }
      DispatchQueue.main.async { completion(result) }
    }
  }
  func apply(_ edit: Edit, onSuccess: (@MainActor @Sendable () -> Void)? = nil) {
    guard ready else { return }
    pendingEdit = PendingEdit()
    begin(localized("Applying edit…"))
    perform({ d in
      try d.apply(edit)
      return try d.render()
    }) { [weak self] result in
      guard let self, self.alive else { return }
      let detectedRegions = self.pendingEdit?.detectedRegions
      self.pendingEdit = nil
      self.busy = false
      switch result {
      case .success(let rendered):
        self.generation += 1
        self.receive(rendered)
        self.message = localized("Edit applied")
        self.onChange?()
        onSuccess?()
      case .failure(let error):
        if let detectedRegions { self.onRegions?(detectedRegions) }
        self.fail(error)
      }
    }
  }
  func extract(
    _ rect: PixelRect,
    completion: @escaping @MainActor @Sendable (RustDocument, RenderedDocument, String) -> Void
  ) {
    guard ready else { return }
    begin(localized("Extracting selection…"))
    let name = (self.name as NSString).deletingPathExtension + "-crop.png"
    perform({ d in
      let new = try d.extract(rect)
      return try (new, new.render())
    }) { [weak self] result in
      guard let self, self.alive else { return }
      self.busy = false
      switch result {
      case .success((let document, let rendered)):
        self.message = localized("Selection extracted")
        completion(document, rendered, name)
        self.onChange?()
      case .failure(let error): self.fail(error)
      }
    }
  }
  func detect() {
    guard ready, !detecting else { return }
    detecting = true
    error = nil
    message = localized("Detecting text…")
    onChange?()
    let token = generation
    perform({ try $0.snapshot() }) { [weak self] result in
      guard let self, self.alive else { return }
      switch result {
      case .failure(let error):
        self.acceptDetection(.failure(error), generation: token)
      case .success(let image):
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
          let regions = Result { try image.detect() }
          DispatchQueue.main.async { [weak self] in
            self?.acceptDetection(regions, generation: token)
          }
        }
      }
    }
  }
  func acceptDetection(_ result: Result<[PixelRect], Error>, generation token: UInt64) {
    guard alive else { return }
    detecting = false
    if pendingEdit != nil {
      if token == generation, case .success(let regions) = result {
        pendingEdit?.detectedRegions = regions
      }
      return
    }
    guard token == generation else {
      message = localized("Image changed. Detect text again.")
      onChange?()
      return
    }
    switch result {
    case .success(let regions):
      onRegions?(regions)
      message = localizedFormat("%ld text regions. Review before applying.", regions.count)
      onChange?()
    case .failure(let error): fail(error)
    }
  }
  func save(
    _ url: URL, settings: SaveSettings? = nil,
    completion: @escaping @MainActor @Sendable (Bool) -> Void
  ) {
    guard ready else {
      completion(false)
      return
    }
    let settings = settings ?? saveSettings
    let options = settings.options(for: ExportFormat.forFilename(url.lastPathComponent))
    begin(localized("Saving image…"))
    perform({ try $0.save(url, options: options) }) { [weak self] result in
      guard let self, self.alive else {
        completion(false)
        return
      }
      self.busy = false
      switch result {
      case .success(let state):
        self.state = state
        self.output = url
        self.saveSettings = settings
        self.name = url.lastPathComponent
        self.message = localizedFormat("Saved %@", self.name)
        self.onChange?()
        completion(true)
      case .failure(let error):
        self.fail(error)
        completion(false)
      }
    }
  }
}
