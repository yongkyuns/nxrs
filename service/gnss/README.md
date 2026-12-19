# GNSS service

Use `gnss_service::GnssService` with a selected `gnss::Device` and a bounded typed
sink. `start_on` supplies the receiver's events unchanged unless an explicit
processor is configured. `publication::<READERS>` and `start_published_on`
provide independent latest fix and satellite readers, preserving reception time,
no-fix state, freshness and terminal failure. The ordered sink also receives UTC,
assistance readiness and other receiver events.

The handle owns one HAL session, including aid submission, cancellation and
joined shutdown. The HAL acquisition task calls the bounded sink directly.
`start_controlled_on` offers optional pause/status control without a forwarding
worker. Errors retain the typed `gnss::DeviceError`. New sessions need new
publication endpoints. The `aiding` module owns reusable UTC qualification,
assistance downloads and artifact caching; callers supply the chosen transport.
The package can be used without IMU, navigation or telemetry.
