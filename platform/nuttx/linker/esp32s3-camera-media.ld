/* Camera media hot code. Keep generic cold initialization, TLS enrollment,
 * and the ordinary allocator in flash. Select linked symbols only. */
*(.literal.*software_jpeg*12SoftwareJpeg*10poll_frame* .text.*software_jpeg*12SoftwareJpeg*10poll_frame*)
*(.literal.*jpeg_encoder*6writer* .text.*jpeg_encoder*6writer*)
*(.literal.mbedtls_aes_* .text.mbedtls_aes_*)
*(.literal.mbedtls_gcm_* .text.mbedtls_gcm_*)
*(.literal.gcm_mult* .text.gcm_mult*)
*(.literal.gcm_gen_table* .text.gcm_gen_table*)
*(.literal.mbedtls_psa_aead_encrypt* .text.mbedtls_psa_aead_encrypt*)
*(.literal.mbedtls_psa_aead_decrypt* .text.mbedtls_psa_aead_decrypt*)
*(.literal.psa_aead_encrypt* .text.psa_aead_encrypt*)
*(.literal.psa_aead_decrypt* .text.psa_aead_decrypt*)
*(.literal.*detector*5model5image10resize_row* .text.*detector*5model5image10resize_row*)
*(.literal.*detector*5model5image7raw_row* .text.*detector*5model5image7raw_row*)
/* These separately linked Rust routines execute once per MCU block or
 * coefficient. Their callers already run from IRAM. */
*(.literal.*jpeg_encoder*4fdct4fdct* .text.*jpeg_encoder*4fdct4fdct*)
*(.literal.*jpeg_encoder*12quantization*8quantize* .text.*jpeg_encoder*12quantization*8quantize*)
*(.literal.*jpeg_encoder*7encoder9get_block* .text.*jpeg_encoder*7encoder9get_block*)
*(.literal.*software_jpeg*8RawImage*11ImageBuffer12fill_buffers* .text.*software_jpeg*8RawImage*11ImageBuffer12fill_buffers*)

*(.literal.camera_quantize_vector .text.camera_quantize_vector)
*(.literal.camera_dct_vector .text.camera_dct_vector)

/* SDK convolution dispatch loops share the instruction cache with the SIMD
 * kernels and JPEG/TLS. Leave the large kernels in flash. */
*(.literal._ZN2dl4base6conv2d* .text._ZN2dl4base6conv2d*)
*(.literal._ZN2dl4base16depthwise_conv2d* .text._ZN2dl4base16depthwise_conv2d*)
