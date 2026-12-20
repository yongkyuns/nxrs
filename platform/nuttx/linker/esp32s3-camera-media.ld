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
