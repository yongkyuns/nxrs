# Historical design notes

These earlier changes remain accessible at their original revisions. Use the current references for new implementation work.

<span id="architecture-and-roadmap-architecture-design-history"></span>
<span id="architecture-and-roadmap"></span>

## Architecture design history

The early architecture plan established ordinary Rust applications on NuttX, portable HAL contracts, explicit worker ownership and profile-selected devices. The current [architecture](architecture.md), [HAL rules](hal-platform-architecture.md) and [build system](build-system.md) describe the implemented design. Use [current status](../website/guide/status.md) and the [issue tracker](https://github.com/yongkyuns/nxrs/issues) for remaining work.

[Original investigation or design, including recorded results](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/architecture-and-roadmap.md).

<span id="component-cleanup-historical-component-organization-cleanup"></span>
<span id="component-cleanup"></span>

## Historical component organization cleanup

The cleanup moved component selection and native preparation into the standard Cargo/profile build path. See [build ownership](build-system.md), [HAL architecture](hal-platform-architecture.md) and [architecture checks](../tools/check-architecture.py) for current boundaries.

[Original investigation or design, including recorded results](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/component-cleanup.md).

<span id="remote-monitoring-remote-monitoring-design-history"></span>
<span id="remote-monitoring"></span>

## Remote monitoring design history

Current camera deployments are described in [camera delivery](camera-detection-delivery.md), [native camera clients](client-camera-architecture.md) and [gateway deployment](../gateway/README.md). This earlier monitoring plan recorded initial coordination and remote network experiments.

[Original investigation or design, including recorded results](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/remote-monitoring.md).

<span id="nuttx-wifi-issue-historical-esp32-s3-wi-fi-investigation"></span>
<span id="nuttx-wifi-issue"></span>

## Historical ESP32-S3 Wi-Fi investigation

This investigation documented an early Wi-Fi association failure. For current association, reconnect and cleanup behavior, use the [Wi-Fi HAL](../hal/wifi/src/lib.rs), [Wi-Fi qualification](../tests/nuttx-std/wifi/README.md) and [maintained patches](upstream-patchsets.md).

[Original investigation or design, including recorded results](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/nuttx-wifi-issue.md).

<span id="esp32s3-camera-driver-changes-historical-esp32-s3-camera-driver-investigation"></span>
<span id="esp32s3-camera-driver-changes"></span>

## Historical ESP32-S3 camera driver investigation

The original private ESP32-S3 camera driver has been retired. Current Freenove profiles use NuttX’s standard capture queue, ESP32-S3 camera lower half and OV3660 sensor driver. See the [camera HAL](../hal/camera/README.md) and [maintained patches](upstream-patchsets.md).

[Original investigation or design, including recorded results](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/ESP32S3_Camera_Driver_Changes.md).
