pub mod nxrs_ {
    pub mod telemetry_ {
        pub mod v1_ {
            /// A capture clock shared by the samples in this batch. Earlier timestamps
            /// have no UTC mapping. All IMU timestamps use monotonic milliseconds.
            #[derive(Debug, Default, PartialEq, Clone, Copy)]
            pub struct Clock {
                pub r#utc_offset_ms: ::core::option::Option<i64>,
                pub r#since_ms: ::core::option::Option<u64>,
            }
            impl Clock {
                /// Return a reference to `utc_offset_ms` as an `Option`
                #[inline]
                pub fn r#utc_offset_ms(&self) -> ::core::option::Option<&i64> {
                    self.r#utc_offset_ms.as_ref()
                }
                /// Return a reference to `since_ms` as an `Option`
                #[inline]
                pub fn r#since_ms(&self) -> ::core::option::Option<&u64> {
                    self.r#since_ms.as_ref()
                }
            }
            impl ::micropb::MessageEncode for Clock {
                const MAX_SIZE: ::core::result::Result<usize, &'static str> = 'msg: {
                    let mut max_size = 0;
                    match ::micropb::const_map!(
                        ::core::result::Result::Ok(8usize), | size | size + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    match ::micropb::const_map!(
                        ::core::result::Result::Ok(10usize), | size | size + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    ::core::result::Result::Ok(max_size)
                };
                fn encode<IMPL_MICROPB_WRITE: ::micropb::PbWrite>(
                    &self,
                    encoder: &mut ::micropb::PbEncoder<IMPL_MICROPB_WRITE>,
                ) -> Result<(), IMPL_MICROPB_WRITE::Error> {
                    use ::micropb::{PbMap, FieldEncode};
                    {
                        if let ::core::option::Option::Some(val_ref) = self
                            .r#utc_offset_ms()
                        {
                            encoder.encode_varint32(9u32)?;
                            encoder.encode_sfixed64(*val_ref as _)?;
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self.r#since_ms()
                        {
                            encoder.encode_varint32(16u32)?;
                            encoder.encode_varint64(*val_ref as _)?;
                        }
                    }
                    Ok(())
                }
                fn compute_size(&self) -> usize {
                    use ::micropb::{PbMap, FieldEncode};
                    let mut size = 0;
                    {
                        if let ::core::option::Option::Some(val_ref) = self
                            .r#utc_offset_ms()
                        {
                            size += 1usize + 8;
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self.r#since_ms()
                        {
                            size
                                += 1usize + ::micropb::size::sizeof_varint64(*val_ref as _);
                        }
                    }
                    size
                }
            }
            /// A block carries consecutive readings from one source. Packed sequence
            /// deltas are omitted when every sequence advances by one. Elapsed time
            /// is a wrapping difference in milliseconds, preserving the full u64 range.
            #[derive(Debug, Default, PartialEq, Clone)]
            pub struct ImuBlock {
                pub r#first_sequence: ::core::option::Option<u32>,
                pub r#first_time_ms: ::core::option::Option<u64>,
                pub r#sequence_deltas: ::arrayvec::ArrayVec<u32, 15>,
                pub r#elapsed_ms: ::arrayvec::ArrayVec<u64, 15>,
                /// Bit i selects float values for reading i; a clear bit selects counts.
                /// Each reading contributes exactly six X/Y/Z acceleration and gyro axes.
                pub r#float_mask: ::core::option::Option<u32>,
                pub r#counts: ::arrayvec::ArrayVec<i16, 96>,
                pub r#values: ::arrayvec::ArrayVec<f32, 96>,
            }
            impl ImuBlock {
                /// Return a reference to `first_sequence` as an `Option`
                #[inline]
                pub fn r#first_sequence(&self) -> ::core::option::Option<&u32> {
                    self.r#first_sequence.as_ref()
                }
                /// Return a reference to `first_time_ms` as an `Option`
                #[inline]
                pub fn r#first_time_ms(&self) -> ::core::option::Option<&u64> {
                    self.r#first_time_ms.as_ref()
                }
                /// Return a reference to `float_mask` as an `Option`
                #[inline]
                pub fn r#float_mask(&self) -> ::core::option::Option<&u32> {
                    self.r#float_mask.as_ref()
                }
            }
            impl ::micropb::MessageEncode for ImuBlock {
                const MAX_SIZE: ::core::result::Result<usize, &'static str> = 'msg: {
                    let mut max_size = 0;
                    match ::micropb::const_map!(
                        ::core::result::Result::Ok(5usize), | size | size + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    match ::micropb::const_map!(
                        ::core::result::Result::Ok(10usize), | size | size + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    match ::micropb::const_map!(
                        ::core::result::Result::Ok(5usize), | size |
                        ::micropb::size::sizeof_len_record(15usize * size) + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    match ::micropb::const_map!(
                        ::core::result::Result::Ok(10usize), | size |
                        ::micropb::size::sizeof_len_record(15usize * size) + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    match ::micropb::const_map!(
                        ::core::result::Result::Ok(5usize), | size | size + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    match ::micropb::const_map!(
                        ::core::result::Result::Ok(3usize), | size |
                        ::micropb::size::sizeof_len_record(96usize * size) + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    match ::micropb::const_map!(
                        ::core::result::Result::Ok(4usize), | size |
                        ::micropb::size::sizeof_len_record(96usize * size) + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    ::core::result::Result::Ok(max_size)
                };
                fn encode<IMPL_MICROPB_WRITE: ::micropb::PbWrite>(
                    &self,
                    encoder: &mut ::micropb::PbEncoder<IMPL_MICROPB_WRITE>,
                ) -> Result<(), IMPL_MICROPB_WRITE::Error> {
                    use ::micropb::{PbMap, FieldEncode};
                    {
                        if let ::core::option::Option::Some(val_ref) = self
                            .r#first_sequence()
                        {
                            encoder.encode_varint32(8u32)?;
                            encoder.encode_varint32(*val_ref as _)?;
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self
                            .r#first_time_ms()
                        {
                            encoder.encode_varint32(16u32)?;
                            encoder.encode_varint64(*val_ref as _)?;
                        }
                    }
                    {
                        if !self.r#sequence_deltas.is_empty() {
                            let len = ::micropb::size::sizeof_packed(
                                &self.r#sequence_deltas,
                                |val_ref| ::micropb::size::sizeof_varint32(*val_ref as _),
                            );
                            encoder.encode_varint32(26u32)?;
                            encoder
                                .encode_packed(
                                    len,
                                    &self.r#sequence_deltas,
                                    |encoder, val| {
                                        let val_ref = &val;
                                        encoder.encode_varint32(*val_ref as _)
                                    },
                                )?;
                        }
                    }
                    {
                        if !self.r#elapsed_ms.is_empty() {
                            let len = ::micropb::size::sizeof_packed(
                                &self.r#elapsed_ms,
                                |val_ref| ::micropb::size::sizeof_varint64(*val_ref as _),
                            );
                            encoder.encode_varint32(34u32)?;
                            encoder
                                .encode_packed(
                                    len,
                                    &self.r#elapsed_ms,
                                    |encoder, val| {
                                        let val_ref = &val;
                                        encoder.encode_varint64(*val_ref as _)
                                    },
                                )?;
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self
                            .r#float_mask()
                        {
                            encoder.encode_varint32(40u32)?;
                            encoder.encode_varint32(*val_ref as _)?;
                        }
                    }
                    {
                        if !self.r#counts.is_empty() {
                            let len = ::micropb::size::sizeof_packed(
                                &self.r#counts,
                                |val_ref| ::micropb::size::sizeof_sint32(*val_ref as _),
                            );
                            encoder.encode_varint32(50u32)?;
                            encoder
                                .encode_packed(
                                    len,
                                    &self.r#counts,
                                    |encoder, val| {
                                        let val_ref = &val;
                                        encoder.encode_sint32(*val_ref as _)
                                    },
                                )?;
                        }
                    }
                    {
                        if !self.r#values.is_empty() {
                            let len = self.r#values.len() * 4usize;
                            encoder.encode_varint32(58u32)?;
                            encoder
                                .encode_packed(
                                    len,
                                    &self.r#values,
                                    |encoder, val| {
                                        let val_ref = &val;
                                        encoder.encode_float(*val_ref)
                                    },
                                )?;
                        }
                    }
                    Ok(())
                }
                fn compute_size(&self) -> usize {
                    use ::micropb::{PbMap, FieldEncode};
                    let mut size = 0;
                    {
                        if let ::core::option::Option::Some(val_ref) = self
                            .r#first_sequence()
                        {
                            size
                                += 1usize + ::micropb::size::sizeof_varint32(*val_ref as _);
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self
                            .r#first_time_ms()
                        {
                            size
                                += 1usize + ::micropb::size::sizeof_varint64(*val_ref as _);
                        }
                    }
                    {
                        if !self.r#sequence_deltas.is_empty() {
                            let len = ::micropb::size::sizeof_packed(
                                &self.r#sequence_deltas,
                                |val_ref| ::micropb::size::sizeof_varint32(*val_ref as _),
                            );
                            size += 1usize + ::micropb::size::sizeof_len_record(len);
                        }
                    }
                    {
                        if !self.r#elapsed_ms.is_empty() {
                            let len = ::micropb::size::sizeof_packed(
                                &self.r#elapsed_ms,
                                |val_ref| ::micropb::size::sizeof_varint64(*val_ref as _),
                            );
                            size += 1usize + ::micropb::size::sizeof_len_record(len);
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self
                            .r#float_mask()
                        {
                            size
                                += 1usize + ::micropb::size::sizeof_varint32(*val_ref as _);
                        }
                    }
                    {
                        if !self.r#counts.is_empty() {
                            let len = ::micropb::size::sizeof_packed(
                                &self.r#counts,
                                |val_ref| ::micropb::size::sizeof_sint32(*val_ref as _),
                            );
                            size += 1usize + ::micropb::size::sizeof_len_record(len);
                        }
                    }
                    {
                        if !self.r#values.is_empty() {
                            let len = self.r#values.len() * 4usize;
                            size += 1usize + ::micropb::size::sizeof_len_record(len);
                        }
                    }
                    size
                }
            }
            #[derive(Debug, Default, PartialEq, Clone)]
            pub struct GnssFix {
                pub r#sequence: ::core::option::Option<u32>,
                pub r#time_ms: ::core::option::Option<u64>,
                pub r#latitude_deg: ::core::option::Option<f64>,
                pub r#longitude_deg: ::core::option::Option<f64>,
                pub r#speed_mps: ::core::option::Option<f32>,
                pub r#submillisecond_us: ::core::option::Option<u32>,
                pub r#capture_time: ::core::option::Option<bool>,
                pub r#altitude_m: ::core::option::Option<f64>,
                pub r#velocity_ned_mps: ::arrayvec::ArrayVec<f32, 3>,
                pub r#horizontal_accuracy_m: ::core::option::Option<f32>,
                pub r#vertical_accuracy_m: ::core::option::Option<f32>,
                pub r#speed_accuracy_mps: ::core::option::Option<f32>,
            }
            impl GnssFix {
                /// Return a reference to `sequence` as an `Option`
                #[inline]
                pub fn r#sequence(&self) -> ::core::option::Option<&u32> {
                    self.r#sequence.as_ref()
                }
                /// Return a reference to `time_ms` as an `Option`
                #[inline]
                pub fn r#time_ms(&self) -> ::core::option::Option<&u64> {
                    self.r#time_ms.as_ref()
                }
                /// Return a reference to `latitude_deg` as an `Option`
                #[inline]
                pub fn r#latitude_deg(&self) -> ::core::option::Option<&f64> {
                    self.r#latitude_deg.as_ref()
                }
                /// Return a reference to `longitude_deg` as an `Option`
                #[inline]
                pub fn r#longitude_deg(&self) -> ::core::option::Option<&f64> {
                    self.r#longitude_deg.as_ref()
                }
                /// Return a reference to `speed_mps` as an `Option`
                #[inline]
                pub fn r#speed_mps(&self) -> ::core::option::Option<&f32> {
                    self.r#speed_mps.as_ref()
                }
                /// Return a reference to `submillisecond_us` as an `Option`
                #[inline]
                pub fn r#submillisecond_us(&self) -> ::core::option::Option<&u32> {
                    self.r#submillisecond_us.as_ref()
                }
                /// Return a reference to `capture_time` as an `Option`
                #[inline]
                pub fn r#capture_time(&self) -> ::core::option::Option<&bool> {
                    self.r#capture_time.as_ref()
                }
                /// Return a reference to `altitude_m` as an `Option`
                #[inline]
                pub fn r#altitude_m(&self) -> ::core::option::Option<&f64> {
                    self.r#altitude_m.as_ref()
                }
                /// Return a reference to `horizontal_accuracy_m` as an `Option`
                #[inline]
                pub fn r#horizontal_accuracy_m(&self) -> ::core::option::Option<&f32> {
                    self.r#horizontal_accuracy_m.as_ref()
                }
                /// Return a reference to `vertical_accuracy_m` as an `Option`
                #[inline]
                pub fn r#vertical_accuracy_m(&self) -> ::core::option::Option<&f32> {
                    self.r#vertical_accuracy_m.as_ref()
                }
                /// Return a reference to `speed_accuracy_mps` as an `Option`
                #[inline]
                pub fn r#speed_accuracy_mps(&self) -> ::core::option::Option<&f32> {
                    self.r#speed_accuracy_mps.as_ref()
                }
            }
            impl ::micropb::MessageEncode for GnssFix {
                const MAX_SIZE: ::core::result::Result<usize, &'static str> = 'msg: {
                    let mut max_size = 0;
                    match ::micropb::const_map!(
                        ::core::result::Result::Ok(5usize), | size | size + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    match ::micropb::const_map!(
                        ::core::result::Result::Ok(10usize), | size | size + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    match ::micropb::const_map!(
                        ::core::result::Result::Ok(8usize), | size | size + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    match ::micropb::const_map!(
                        ::core::result::Result::Ok(8usize), | size | size + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    match ::micropb::const_map!(
                        ::core::result::Result::Ok(4usize), | size | size + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    match ::micropb::const_map!(
                        ::core::result::Result::Ok(5usize), | size | size + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    match ::micropb::const_map!(
                        ::core::result::Result::Ok(1usize), | size | size + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    match ::micropb::const_map!(
                        ::core::result::Result::Ok(8usize), | size | size + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    match ::micropb::const_map!(
                        ::core::result::Result::Ok(4usize), | size |
                        ::micropb::size::sizeof_len_record(3usize * size) + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    match ::micropb::const_map!(
                        ::core::result::Result::Ok(4usize), | size | size + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    match ::micropb::const_map!(
                        ::core::result::Result::Ok(4usize), | size | size + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    match ::micropb::const_map!(
                        ::core::result::Result::Ok(4usize), | size | size + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    ::core::result::Result::Ok(max_size)
                };
                fn encode<IMPL_MICROPB_WRITE: ::micropb::PbWrite>(
                    &self,
                    encoder: &mut ::micropb::PbEncoder<IMPL_MICROPB_WRITE>,
                ) -> Result<(), IMPL_MICROPB_WRITE::Error> {
                    use ::micropb::{PbMap, FieldEncode};
                    {
                        if let ::core::option::Option::Some(val_ref) = self.r#sequence()
                        {
                            encoder.encode_varint32(8u32)?;
                            encoder.encode_varint32(*val_ref as _)?;
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self.r#time_ms() {
                            encoder.encode_varint32(16u32)?;
                            encoder.encode_varint64(*val_ref as _)?;
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self
                            .r#latitude_deg()
                        {
                            encoder.encode_varint32(25u32)?;
                            encoder.encode_double(*val_ref)?;
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self
                            .r#longitude_deg()
                        {
                            encoder.encode_varint32(33u32)?;
                            encoder.encode_double(*val_ref)?;
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self.r#speed_mps()
                        {
                            encoder.encode_varint32(45u32)?;
                            encoder.encode_float(*val_ref)?;
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self
                            .r#submillisecond_us()
                        {
                            encoder.encode_varint32(48u32)?;
                            encoder.encode_varint32(*val_ref as _)?;
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self
                            .r#capture_time()
                        {
                            encoder.encode_varint32(56u32)?;
                            encoder.encode_bool(*val_ref)?;
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self
                            .r#altitude_m()
                        {
                            encoder.encode_varint32(65u32)?;
                            encoder.encode_double(*val_ref)?;
                        }
                    }
                    {
                        if !self.r#velocity_ned_mps.is_empty() {
                            let len = self.r#velocity_ned_mps.len() * 4usize;
                            encoder.encode_varint32(74u32)?;
                            encoder
                                .encode_packed(
                                    len,
                                    &self.r#velocity_ned_mps,
                                    |encoder, val| {
                                        let val_ref = &val;
                                        encoder.encode_float(*val_ref)
                                    },
                                )?;
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self
                            .r#horizontal_accuracy_m()
                        {
                            encoder.encode_varint32(85u32)?;
                            encoder.encode_float(*val_ref)?;
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self
                            .r#vertical_accuracy_m()
                        {
                            encoder.encode_varint32(93u32)?;
                            encoder.encode_float(*val_ref)?;
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self
                            .r#speed_accuracy_mps()
                        {
                            encoder.encode_varint32(101u32)?;
                            encoder.encode_float(*val_ref)?;
                        }
                    }
                    Ok(())
                }
                fn compute_size(&self) -> usize {
                    use ::micropb::{PbMap, FieldEncode};
                    let mut size = 0;
                    {
                        if let ::core::option::Option::Some(val_ref) = self.r#sequence()
                        {
                            size
                                += 1usize + ::micropb::size::sizeof_varint32(*val_ref as _);
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self.r#time_ms() {
                            size
                                += 1usize + ::micropb::size::sizeof_varint64(*val_ref as _);
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self
                            .r#latitude_deg()
                        {
                            size += 1usize + 8;
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self
                            .r#longitude_deg()
                        {
                            size += 1usize + 8;
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self.r#speed_mps()
                        {
                            size += 1usize + 4;
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self
                            .r#submillisecond_us()
                        {
                            size
                                += 1usize + ::micropb::size::sizeof_varint32(*val_ref as _);
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self
                            .r#capture_time()
                        {
                            size += 1usize + 1;
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self
                            .r#altitude_m()
                        {
                            size += 1usize + 8;
                        }
                    }
                    {
                        if !self.r#velocity_ned_mps.is_empty() {
                            let len = self.r#velocity_ned_mps.len() * 4usize;
                            size += 1usize + ::micropb::size::sizeof_len_record(len);
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self
                            .r#horizontal_accuracy_m()
                        {
                            size += 1usize + 4;
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self
                            .r#vertical_accuracy_m()
                        {
                            size += 1usize + 4;
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self
                            .r#speed_accuracy_mps()
                        {
                            size += 1usize + 4;
                        }
                    }
                    size
                }
            }
            /// One die-temperature read on the shared monotonic clock. The Celsius
            /// field is absent when the sensor read fails.
            #[derive(Debug, Default, PartialEq, Clone, Copy)]
            pub struct Temperature {
                pub r#imu: ::core::option::Option<u32>,
                pub r#sequence: ::core::option::Option<u32>,
                pub r#timestamp_us: ::core::option::Option<u64>,
                pub r#celsius: ::core::option::Option<f32>,
            }
            impl Temperature {
                /// Return a reference to `imu` as an `Option`
                #[inline]
                pub fn r#imu(&self) -> ::core::option::Option<&u32> {
                    self.r#imu.as_ref()
                }
                /// Return a reference to `sequence` as an `Option`
                #[inline]
                pub fn r#sequence(&self) -> ::core::option::Option<&u32> {
                    self.r#sequence.as_ref()
                }
                /// Return a reference to `timestamp_us` as an `Option`
                #[inline]
                pub fn r#timestamp_us(&self) -> ::core::option::Option<&u64> {
                    self.r#timestamp_us.as_ref()
                }
                /// Return a reference to `celsius` as an `Option`
                #[inline]
                pub fn r#celsius(&self) -> ::core::option::Option<&f32> {
                    self.r#celsius.as_ref()
                }
            }
            impl ::micropb::MessageEncode for Temperature {
                const MAX_SIZE: ::core::result::Result<usize, &'static str> = 'msg: {
                    let mut max_size = 0;
                    match ::micropb::const_map!(
                        ::core::result::Result::Ok(5usize), | size | size + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    match ::micropb::const_map!(
                        ::core::result::Result::Ok(5usize), | size | size + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    match ::micropb::const_map!(
                        ::core::result::Result::Ok(10usize), | size | size + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    match ::micropb::const_map!(
                        ::core::result::Result::Ok(4usize), | size | size + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    ::core::result::Result::Ok(max_size)
                };
                fn encode<IMPL_MICROPB_WRITE: ::micropb::PbWrite>(
                    &self,
                    encoder: &mut ::micropb::PbEncoder<IMPL_MICROPB_WRITE>,
                ) -> Result<(), IMPL_MICROPB_WRITE::Error> {
                    use ::micropb::{PbMap, FieldEncode};
                    {
                        if let ::core::option::Option::Some(val_ref) = self.r#imu() {
                            encoder.encode_varint32(8u32)?;
                            encoder.encode_varint32(*val_ref as _)?;
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self.r#sequence()
                        {
                            encoder.encode_varint32(16u32)?;
                            encoder.encode_varint32(*val_ref as _)?;
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self
                            .r#timestamp_us()
                        {
                            encoder.encode_varint32(24u32)?;
                            encoder.encode_varint64(*val_ref as _)?;
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self.r#celsius() {
                            encoder.encode_varint32(37u32)?;
                            encoder.encode_float(*val_ref)?;
                        }
                    }
                    Ok(())
                }
                fn compute_size(&self) -> usize {
                    use ::micropb::{PbMap, FieldEncode};
                    let mut size = 0;
                    {
                        if let ::core::option::Option::Some(val_ref) = self.r#imu() {
                            size
                                += 1usize + ::micropb::size::sizeof_varint32(*val_ref as _);
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self.r#sequence()
                        {
                            size
                                += 1usize + ::micropb::size::sizeof_varint32(*val_ref as _);
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self
                            .r#timestamp_us()
                        {
                            size
                                += 1usize + ::micropb::size::sizeof_varint64(*val_ref as _);
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self.r#celsius() {
                            size += 1usize + 4;
                        }
                    }
                    size
                }
            }
            #[derive(Debug, Default, PartialEq, Clone, Copy)]
            pub struct Overflow {
                pub r#source: ::core::option::Option<u32>,
                pub r#sequence: ::core::option::Option<u32>,
            }
            impl Overflow {
                /// Return a reference to `source` as an `Option`
                #[inline]
                pub fn r#source(&self) -> ::core::option::Option<&u32> {
                    self.r#source.as_ref()
                }
                /// Return a reference to `sequence` as an `Option`
                #[inline]
                pub fn r#sequence(&self) -> ::core::option::Option<&u32> {
                    self.r#sequence.as_ref()
                }
            }
            impl ::micropb::MessageEncode for Overflow {
                const MAX_SIZE: ::core::result::Result<usize, &'static str> = 'msg: {
                    let mut max_size = 0;
                    match ::micropb::const_map!(
                        ::core::result::Result::Ok(5usize), | size | size + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    match ::micropb::const_map!(
                        ::core::result::Result::Ok(5usize), | size | size + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    ::core::result::Result::Ok(max_size)
                };
                fn encode<IMPL_MICROPB_WRITE: ::micropb::PbWrite>(
                    &self,
                    encoder: &mut ::micropb::PbEncoder<IMPL_MICROPB_WRITE>,
                ) -> Result<(), IMPL_MICROPB_WRITE::Error> {
                    use ::micropb::{PbMap, FieldEncode};
                    {
                        if let ::core::option::Option::Some(val_ref) = self.r#source() {
                            encoder.encode_varint32(8u32)?;
                            encoder.encode_varint32(*val_ref as _)?;
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self.r#sequence()
                        {
                            encoder.encode_varint32(16u32)?;
                            encoder.encode_varint32(*val_ref as _)?;
                        }
                    }
                    Ok(())
                }
                fn compute_size(&self) -> usize {
                    use ::micropb::{PbMap, FieldEncode};
                    let mut size = 0;
                    {
                        if let ::core::option::Option::Some(val_ref) = self.r#source() {
                            size
                                += 1usize + ::micropb::size::sizeof_varint32(*val_ref as _);
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self.r#sequence()
                        {
                            size
                                += 1usize + ::micropb::size::sizeof_varint32(*val_ref as _);
                        }
                    }
                    size
                }
            }
            /// Repeated fields preserve order within a source. Independent sources can
            /// interleave on the wire. The overflow field by itself terminates a capture.
            #[derive(Debug, Default, PartialEq, Clone)]
            pub struct SensorBatch {
                pub r#imu1: ::arrayvec::ArrayVec<ImuBlock, 1>,
                pub r#imu2: ::arrayvec::ArrayVec<ImuBlock, 1>,
                pub r#gnss: ::arrayvec::ArrayVec<GnssFix, 8>,
                pub r#clock: ::core::option::Option<Clock>,
                pub r#overflow: ::core::option::Option<Overflow>,
                pub r#temperature: ::arrayvec::ArrayVec<Temperature, 16>,
            }
            impl SensorBatch {
                /// Return a reference to `clock` as an `Option`
                #[inline]
                pub fn r#clock(&self) -> ::core::option::Option<&Clock> {
                    self.r#clock.as_ref()
                }
                /// Return a reference to `overflow` as an `Option`
                #[inline]
                pub fn r#overflow(&self) -> ::core::option::Option<&Overflow> {
                    self.r#overflow.as_ref()
                }
            }
            impl ::micropb::MessageEncode for SensorBatch {
                const MAX_SIZE: ::core::result::Result<usize, &'static str> = 'msg: {
                    let mut max_size = 0;
                    match ::micropb::const_map!(
                        ::micropb::const_map!(< ImuBlock as ::micropb::MessageEncode >
                        ::MAX_SIZE, | size | ::micropb::size::sizeof_len_record(size)), |
                        size | (size + 1usize) * 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    match ::micropb::const_map!(
                        ::micropb::const_map!(< ImuBlock as ::micropb::MessageEncode >
                        ::MAX_SIZE, | size | ::micropb::size::sizeof_len_record(size)), |
                        size | (size + 1usize) * 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    match ::micropb::const_map!(
                        ::micropb::const_map!(< GnssFix as ::micropb::MessageEncode >
                        ::MAX_SIZE, | size | ::micropb::size::sizeof_len_record(size)), |
                        size | (size + 1usize) * 8usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    match ::micropb::const_map!(
                        ::micropb::const_map!(< Clock as ::micropb::MessageEncode >
                        ::MAX_SIZE, | size | ::micropb::size::sizeof_len_record(size)), |
                        size | size + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    match ::micropb::const_map!(
                        ::micropb::const_map!(< Overflow as ::micropb::MessageEncode >
                        ::MAX_SIZE, | size | ::micropb::size::sizeof_len_record(size)), |
                        size | size + 1usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    match ::micropb::const_map!(
                        ::micropb::const_map!(< Temperature as ::micropb::MessageEncode >
                        ::MAX_SIZE, | size | ::micropb::size::sizeof_len_record(size)), |
                        size | (size + 1usize) * 16usize
                    ) {
                        ::core::result::Result::Ok(size) => {
                            max_size += size;
                        }
                        ::core::result::Result::Err(err) => {
                            break 'msg (::core::result::Result::<usize, _>::Err(err));
                        }
                    }
                    ::core::result::Result::Ok(max_size)
                };
                fn encode<IMPL_MICROPB_WRITE: ::micropb::PbWrite>(
                    &self,
                    encoder: &mut ::micropb::PbEncoder<IMPL_MICROPB_WRITE>,
                ) -> Result<(), IMPL_MICROPB_WRITE::Error> {
                    use ::micropb::{PbMap, FieldEncode};
                    {
                        for (i, val_ref) in self.r#imu1.iter().enumerate() {
                            encoder.encode_varint32(10u32)?;
                            val_ref.encode_len_delimited(encoder)?;
                        }
                    }
                    {
                        for (i, val_ref) in self.r#imu2.iter().enumerate() {
                            encoder.encode_varint32(18u32)?;
                            val_ref.encode_len_delimited(encoder)?;
                        }
                    }
                    {
                        for (i, val_ref) in self.r#gnss.iter().enumerate() {
                            encoder.encode_varint32(26u32)?;
                            val_ref.encode_len_delimited(encoder)?;
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self.r#clock() {
                            encoder.encode_varint32(34u32)?;
                            val_ref.encode_len_delimited(encoder)?;
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self.r#overflow()
                        {
                            encoder.encode_varint32(42u32)?;
                            val_ref.encode_len_delimited(encoder)?;
                        }
                    }
                    {
                        for (i, val_ref) in self.r#temperature.iter().enumerate() {
                            encoder.encode_varint32(50u32)?;
                            val_ref.encode_len_delimited(encoder)?;
                        }
                    }
                    Ok(())
                }
                fn compute_size(&self) -> usize {
                    use ::micropb::{PbMap, FieldEncode};
                    let mut size = 0;
                    {
                        for (i, val_ref) in self.r#imu1.iter().enumerate() {
                            size
                                += 1usize
                                    + ::micropb::size::sizeof_len_record(
                                        val_ref.compute_size(),
                                    );
                        }
                    }
                    {
                        for (i, val_ref) in self.r#imu2.iter().enumerate() {
                            size
                                += 1usize
                                    + ::micropb::size::sizeof_len_record(
                                        val_ref.compute_size(),
                                    );
                        }
                    }
                    {
                        for (i, val_ref) in self.r#gnss.iter().enumerate() {
                            size
                                += 1usize
                                    + ::micropb::size::sizeof_len_record(
                                        val_ref.compute_size(),
                                    );
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self.r#clock() {
                            size
                                += 1usize
                                    + ::micropb::size::sizeof_len_record(
                                        val_ref.compute_size(),
                                    );
                        }
                    }
                    {
                        if let ::core::option::Option::Some(val_ref) = self.r#overflow()
                        {
                            size
                                += 1usize
                                    + ::micropb::size::sizeof_len_record(
                                        val_ref.compute_size(),
                                    );
                        }
                    }
                    {
                        for (i, val_ref) in self.r#temperature.iter().enumerate() {
                            size
                                += 1usize
                                    + ::micropb::size::sizeof_len_record(
                                        val_ref.compute_size(),
                                    );
                        }
                    }
                    size
                }
            }
        }
    }
}
