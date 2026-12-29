# Historical ESP32-S3 camera driver investigation

The original private ESP32-S3 camera driver has been retired. Current Freenove profiles use NuttX’s standard capture queue, ESP32-S3 camera lower half and OV3660 sensor driver. See the [camera HAL](../hal/camera/README.md) and [maintained patches](upstream-patchsets.md).

[Original investigation or design, including recorded results](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/ESP32S3_Camera_Driver_Changes.md).
