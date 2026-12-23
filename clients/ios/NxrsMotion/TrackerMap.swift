@preconcurrency import CoreLocation
import MapKit
import SwiftUI
import NxrsTrackerCore

enum MapSource: String, CaseIterable {
    case phone = "iPhone", fused = "Fused", gnss = "GNSS"

    var color: UIColor {
        switch self {
        case .phone: .systemBlue
        case .fused: UIColor(red: 0.04, green: 0.59, blue: 0.48, alpha: 1)
        case .gnss: .systemOrange
        }
    }
}

struct MapPoint: Equatable, Sendable {
    let latitude: Double
    let longitude: Double
    var heading: Double? = nil
    var startsSegment = false

    var coordinate: CLLocationCoordinate2D {
        .init(latitude: latitude, longitude: longitude)
    }

    func course(from previous: MapPoint) -> Double? {
        let start = CLLocation(latitude: previous.latitude, longitude: previous.longitude)
        let end = CLLocation(latitude: latitude, longitude: longitude)
        guard end.distance(from: start) >= 2 else { return nil }
        let a = previous.latitude * .pi / 180, b = latitude * .pi / 180
        let delta = (longitude - previous.longitude) * .pi / 180
        let y = sin(delta) * cos(b)
        let x = cos(a) * sin(b) - sin(a) * cos(b) * cos(delta)
        return (atan2(y, x) * 180 / .pi + 360).truncatingRemainder(dividingBy: 360)
    }
}

struct MapTrack: Equatable {
    var point: MapPoint?
    var route: [MapPoint] = []

    init(point: MapPoint? = nil, route: [MapPoint] = []) {
        self.point = point
        self.route = route
    }

    init(route: [MapPoint], showCurrent: Bool) {
        self.route = route
        if showCurrent, var last = route.last {
            if last.heading == nil && !last.startsSegment {
                var candidates: [MapPoint] = []
                for previous in route.dropLast().suffix(8).reversed() {
                    candidates.append(previous)
                    if previous.startsSegment { break }
                }
                last.heading = candidates.lazy.compactMap { last.course(from: $0) }.first
            }
            point = last
        }
    }

    /// Recorded fixes remain in the trail during an outage. A current marker
    /// is only valid near its own observation time.
    static func playback(_ points: [TrackerPlayback.Point], in recording: TrackerPlayback, at elapsed: Double) -> MapTrack {
        let window = recording.points(points, at: elapsed)
        let route = window.enumerated().map { index, point in
            let gap = index > 0 && point.timeMS - window[index - 1].timeMS > 3_000
            return MapPoint(latitude: point.latitude, longitude: point.longitude,
                            heading: point.headingDegrees.map(Double.init), startsSegment: gap)
        }
        let target = recording.time(at: elapsed)
        let current = window.last.map { target - $0.timeMS <= 3_000 } ?? false
        return MapTrack(route: route, showCurrent: current)
    }
}

@MainActor final class PhoneLocation: NSObject, ObservableObject, @preconcurrency CLLocationManagerDelegate {
    @Published private(set) var point: MapPoint?
    @Published private(set) var authorization = CLAuthorizationStatus.notDetermined
    private let manager = CLLocationManager()
    private var enabled = false
    private var expiry: Task<Void, Never>?
    #if DEBUG
    private var preview = false
    #endif

    override init() {
        super.init()
        manager.delegate = self
        manager.desiredAccuracy = kCLLocationAccuracyBest
        manager.distanceFilter = kCLDistanceFilterNone
        manager.pausesLocationUpdatesAutomatically = false
        manager.headingFilter = 5
        authorization = manager.authorizationStatus
    }

    func setActive(_ active: Bool) {
        enabled = active
        if active, authorization == .authorizedWhenInUse || authorization == .authorizedAlways {
            manager.startUpdatingLocation()
            if CLLocationManager.headingAvailable() { manager.startUpdatingHeading() }
        } else {
            manager.stopUpdatingLocation()
            manager.stopUpdatingHeading()
            expiry?.cancel()
            point = nil
        }
    }

    #if DEBUG
    func showPreview() {
        preview = true
        point = MapPoint(latitude: 37.5662, longitude: 126.9763, heading: 38)
        authorization = .authorizedWhenInUse
    }
    #endif

    func request() { manager.requestWhenInUseAuthorization() }

    func locationManagerDidChangeAuthorization(_ manager: CLLocationManager) {
        #if DEBUG
        guard !preview else { return }
        #endif
        authorization = manager.authorizationStatus
        setActive(enabled)
    }

    func locationManager(_ manager: CLLocationManager, didUpdateLocations locations: [CLLocation]) {
        guard enabled, let location = locations.last, location.horizontalAccuracy >= 0,
              abs(location.timestamp.timeIntervalSinceNow) < 15 else { return }
        expiry?.cancel()
        expiry = Task { [weak self] in
            do { try await Task.sleep(nanoseconds: 15_000_000_000) } catch { return }
            self?.point = nil
        }
        point = MapPoint(latitude: location.coordinate.latitude, longitude: location.coordinate.longitude,
                         heading: location.course >= 0 && location.speed > 0.5 ? location.course : point?.heading)
    }

    func locationManager(_ manager: CLLocationManager, didUpdateHeading heading: CLHeading) {
        guard enabled, heading.headingAccuracy >= 0, heading.trueHeading >= 0 else { return }
        point?.heading = heading.trueHeading
    }

    func locationManager(_ manager: CLLocationManager, didFailWithError error: Error) { point = nil }
}

struct TrackerMap: UIViewRepresentable {
    let tracks: [MapSource: MapTrack]
    let recenter: Int
    var follows = false

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> MKMapView {
        let map = MKMapView()
        map.delegate = context.coordinator
        map.isRotateEnabled = false // Marker bearings are relative to map north.
        map.isPitchEnabled = false
        map.pointOfInterestFilter = .excludingAll
        return map
    }

    func updateUIView(_ map: MKMapView, context: Context) {
        let owner = context.coordinator
        for source in MapSource.allCases {
            let track = tracks[source] ?? MapTrack()
            guard owner.tracks[source] != track else { continue }
            let previous = owner.tracks[source]
            owner.tracks[source] = track
            if let point = track.point {
                let pin = owner.pins[source] ?? Pin(source: source)
                pin.coordinate = point.coordinate
                pin.heading = point.heading
                if owner.pins[source] == nil { owner.pins[source] = pin; map.addAnnotation(pin) }
                if let view = map.view(for: pin) as? PinView { view.configure(pin) }
            } else if let pin = owner.pins.removeValue(forKey: source) {
                map.removeAnnotation(pin)
            }
            if previous?.route != track.route {
                if let overlays = owner.routes.removeValue(forKey: source) { map.removeOverlays(overlays) }
                var lines: [MKPolyline] = []
                var segment: [CLLocationCoordinate2D] = []
                for point in track.route {
                    if point.startsSegment {
                        if segment.count > 1 { lines.append(MKPolyline(coordinates: segment, count: segment.count)) }
                        segment.removeAll(keepingCapacity: true)
                    }
                    segment.append(point.coordinate)
                }
                if segment.count > 1 { lines.append(MKPolyline(coordinates: segment, count: segment.count)) }
                owner.routes[source] = lines
                map.addOverlays(lines)
            }
        }
        let outside = owner.pins.values.contains { !map.visibleMapRect.insetBy(dx: map.visibleMapRect.width * 0.1, dy: map.visibleMapRect.height * 0.1).contains(MKMapPoint($0.coordinate)) }
        if !owner.centered || owner.recenter != recenter || (follows && outside) {
            let coordinates = owner.pins.values.map(\.coordinate)
            let routePoints = owner.tracks.values.flatMap { $0.route.suffix(20).map(\.coordinate) }
            let visibleCoordinates = coordinates + routePoints
            if !coordinates.isEmpty {
                owner.centered = true
                owner.recenter = recenter
                if visibleCoordinates.count == 1 {
                    map.setRegion(.init(center: coordinates[0], latitudinalMeters: 350, longitudinalMeters: 350), animated: false)
                } else {
                    let rect = visibleCoordinates.reduce(MKMapRect.null) { rect, coordinate in
                        let point = MKMapPoint(coordinate)
                        return rect.union(MKMapRect(x: point.x - 350, y: point.y - 350, width: 700, height: 700))
                    }
                    map.setVisibleMapRect(rect, edgePadding: .init(top: 50, left: 50, bottom: 50, right: 50), animated: false)
                }
            }
        }
    }

    final class Pin: NSObject, MKAnnotation {
        let source: MapSource
        @objc dynamic var coordinate = CLLocationCoordinate2D()
        var heading: Double?
        var title: String? { source.rawValue }
        init(source: MapSource) { self.source = source }
    }

    final class PinView: MKAnnotationView {
        private let symbol = UIImageView(frame: CGRect(x: 5, y: 5, width: 26, height: 26))
        override init(annotation: MKAnnotation?, reuseIdentifier: String?) {
            super.init(annotation: annotation, reuseIdentifier: reuseIdentifier)
            frame = CGRect(x: 0, y: 0, width: 36, height: 36)
            layer.cornerRadius = 18
            layer.borderWidth = 2
            layer.borderColor = UIColor.white.cgColor
            layer.shadowColor = UIColor.black.cgColor
            layer.shadowOpacity = 0.25
            layer.shadowRadius = 4
            symbol.tintColor = .white
            symbol.contentMode = .scaleAspectFit
            addSubview(symbol)
            canShowCallout = true
            displayPriority = .required
            collisionMode = .circle
        }
        required init?(coder: NSCoder) { nil }
        func configure(_ pin: Pin) {
            // Concentric markers remain identifiable when the two tracker
            // estimates coincide. All centers stay at their measured coordinates.
            let diameter: CGFloat
            switch pin.source {
            case .phone: diameter = 46; zPriority = .min
            case .gnss: diameter = 40; zPriority = .defaultUnselected
            case .fused: diameter = 30; zPriority = .max
            }
            bounds.size = CGSize(width: diameter, height: diameter)
            layer.cornerRadius = diameter / 2
            symbol.transform = .identity
            symbol.frame = bounds.insetBy(dx: 6, dy: 6)
            backgroundColor = pin.source.color
            symbol.image = UIImage(systemName: pin.heading == nil ? "circle.fill" : "location.north.fill")
            symbol.transform = CGAffineTransform(rotationAngle: (pin.heading ?? 0) * .pi / 180)
            accessibilityLabel = pin.source.rawValue
        }
    }

    final class Coordinator: NSObject, MKMapViewDelegate {
        var tracks: [MapSource: MapTrack] = [:]
        var pins: [MapSource: Pin] = [:]
        var routes: [MapSource: [MKPolyline]] = [:]
        var centered = false
        var recenter = -1

        func mapView(_ mapView: MKMapView, viewFor annotation: MKAnnotation) -> MKAnnotationView? {
            guard let pin = annotation as? Pin else { return nil }
            let view = (mapView.dequeueReusableAnnotationView(withIdentifier: "position") as? PinView)
                ?? PinView(annotation: pin, reuseIdentifier: "position")
            view.annotation = pin
            view.configure(pin)
            return view
        }
        func mapView(_ mapView: MKMapView, rendererFor overlay: MKOverlay) -> MKOverlayRenderer {
            guard let line = overlay as? MKPolyline else { return MKOverlayRenderer(overlay: overlay) }
            let renderer = MKPolylineRenderer(polyline: line)
            renderer.strokeColor = routes.first(where: { $0.value.contains(where: { $0 === line }) })?.key.color ?? .systemGray
            renderer.lineWidth = 3
            return renderer
        }
    }
}
