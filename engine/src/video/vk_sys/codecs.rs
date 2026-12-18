//! H.264, H.265, AV1, and VP9 Vulkan Video decode standard & KHR structs.
//!
//! `StdVideo*` structs preserve exact Khronos `vk_video/*.h` field names; `VkVideoDecode*KHR`
//! structs use idiomatic `snake_case`. Every struct layout and bitfield mask is verified
//! at compile time against Khronos Vulkan 1.4.370 headers.

#![allow(non_camel_case_types, non_snake_case, dead_code)]

use ::core::ffi::{CStr, c_void};

use super::*;

pub const VK_STD_VULKAN_VIDEO_CODEC_H264_DECODE_EXTENSION_NAME: &CStr =
    c"VK_STD_vulkan_video_codec_h264_decode";
pub const VK_STD_VULKAN_VIDEO_CODEC_H264_DECODE_SPEC_VERSION: u32 = vk_make_video_std_version(1, 0, 0);
pub const VK_STD_VULKAN_VIDEO_CODEC_H265_DECODE_EXTENSION_NAME: &CStr =
    c"VK_STD_vulkan_video_codec_h265_decode";
pub const VK_STD_VULKAN_VIDEO_CODEC_H265_DECODE_SPEC_VERSION: u32 = vk_make_video_std_version(1, 0, 0);
pub const VK_STD_VULKAN_VIDEO_CODEC_AV1_DECODE_EXTENSION_NAME: &CStr =
    c"VK_STD_vulkan_video_codec_av1_decode";
pub const VK_STD_VULKAN_VIDEO_CODEC_AV1_DECODE_SPEC_VERSION: u32 = vk_make_video_std_version(1, 0, 0);
pub const VK_STD_VULKAN_VIDEO_CODEC_VP9_DECODE_EXTENSION_NAME: &CStr =
    c"VK_STD_vulkan_video_codec_vp9_decode";
pub const VK_STD_VULKAN_VIDEO_CODEC_VP9_DECODE_SPEC_VERSION: u32 = vk_make_video_std_version(1, 0, 0);

// Standard codec array-length & sentinel constants
pub const STD_VIDEO_H264_CPB_CNT_LIST_SIZE: usize = 32;
pub const STD_VIDEO_H264_SCALING_LIST_4X4_NUM_LISTS: usize = 6;
pub const STD_VIDEO_H264_SCALING_LIST_4X4_NUM_ELEMENTS: usize = 16;
pub const STD_VIDEO_H264_SCALING_LIST_8X8_NUM_LISTS: usize = 6;
pub const STD_VIDEO_H264_SCALING_LIST_8X8_NUM_ELEMENTS: usize = 64;
pub const STD_VIDEO_H264_MAX_NUM_LIST_REF: usize = 32;
pub const STD_VIDEO_H264_MAX_CHROMA_PLANES: usize = 2;
pub const STD_VIDEO_H264_NO_REFERENCE_PICTURE: u8 = 0xFF;
pub const STD_VIDEO_DECODE_H264_FIELD_ORDER_COUNT_LIST_SIZE: usize = 2;
pub const STD_VIDEO_H265_CPB_CNT_LIST_SIZE: usize = 32;
pub const STD_VIDEO_H265_SUBLAYERS_LIST_SIZE: usize = 7;
pub const STD_VIDEO_H265_SCALING_LIST_4X4_NUM_LISTS: usize = 6;
pub const STD_VIDEO_H265_SCALING_LIST_4X4_NUM_ELEMENTS: usize = 16;
pub const STD_VIDEO_H265_SCALING_LIST_8X8_NUM_LISTS: usize = 6;
pub const STD_VIDEO_H265_SCALING_LIST_8X8_NUM_ELEMENTS: usize = 64;
pub const STD_VIDEO_H265_SCALING_LIST_16X16_NUM_LISTS: usize = 6;
pub const STD_VIDEO_H265_SCALING_LIST_16X16_NUM_ELEMENTS: usize = 64;
pub const STD_VIDEO_H265_SCALING_LIST_32X32_NUM_LISTS: usize = 2;
pub const STD_VIDEO_H265_SCALING_LIST_32X32_NUM_ELEMENTS: usize = 64;
pub const STD_VIDEO_H265_CHROMA_QP_OFFSET_LIST_SIZE: usize = 6;
pub const STD_VIDEO_H265_CHROMA_QP_OFFSET_TILE_COLS_LIST_SIZE: usize = 19;
pub const STD_VIDEO_H265_CHROMA_QP_OFFSET_TILE_ROWS_LIST_SIZE: usize = 21;
pub const STD_VIDEO_H265_PREDICTOR_PALETTE_COMPONENTS_LIST_SIZE: usize = 3;
pub const STD_VIDEO_H265_PREDICTOR_PALETTE_COMP_ENTRIES_LIST_SIZE: usize = 128;
pub const STD_VIDEO_H265_MAX_NUM_LIST_REF: usize = 15;
pub const STD_VIDEO_H265_MAX_CHROMA_PLANES: usize = 2;
pub const STD_VIDEO_H265_MAX_SHORT_TERM_REF_PIC_SETS: usize = 64;
pub const STD_VIDEO_H265_MAX_DPB_SIZE: usize = 16;
pub const STD_VIDEO_H265_MAX_LONG_TERM_REF_PICS_SPS: usize = 32;
pub const STD_VIDEO_H265_MAX_LONG_TERM_PICS: usize = 16;
pub const STD_VIDEO_H265_MAX_DELTA_POC: usize = 48;
pub const STD_VIDEO_H265_NO_REFERENCE_PICTURE: u8 = 0xFF;
pub const STD_VIDEO_DECODE_H265_REF_PIC_SET_LIST_SIZE: usize = 8;
pub const STD_VIDEO_AV1_NUM_REF_FRAMES: usize = 8;
pub const STD_VIDEO_AV1_REFS_PER_FRAME: usize = 7;
pub const STD_VIDEO_AV1_TOTAL_REFS_PER_FRAME: usize = 8;
pub const STD_VIDEO_AV1_MAX_TILE_COLS: usize = 64;
pub const STD_VIDEO_AV1_MAX_TILE_ROWS: usize = 64;
pub const STD_VIDEO_AV1_MAX_SEGMENTS: usize = 8;
pub const STD_VIDEO_AV1_SEG_LVL_MAX: usize = 8;
pub const STD_VIDEO_AV1_PRIMARY_REF_NONE: u8 = 7;
pub const STD_VIDEO_AV1_SELECT_INTEGER_MV: u8 = 2;
pub const STD_VIDEO_AV1_SELECT_SCREEN_CONTENT_TOOLS: u8 = 2;
pub const STD_VIDEO_AV1_SKIP_MODE_FRAMES: usize = 2;
pub const STD_VIDEO_AV1_MAX_LOOP_FILTER_STRENGTHS: usize = 4;
pub const STD_VIDEO_AV1_LOOP_FILTER_ADJUSTMENTS: usize = 2;
pub const STD_VIDEO_AV1_MAX_CDEF_FILTER_STRENGTHS: usize = 8;
pub const STD_VIDEO_AV1_MAX_NUM_PLANES: usize = 3;
pub const STD_VIDEO_AV1_GLOBAL_MOTION_PARAMS: usize = 6;
pub const STD_VIDEO_AV1_MAX_NUM_Y_POINTS: usize = 14;
pub const STD_VIDEO_AV1_MAX_NUM_CB_POINTS: usize = 10;
pub const STD_VIDEO_AV1_MAX_NUM_CR_POINTS: usize = 10;
pub const STD_VIDEO_AV1_MAX_NUM_POS_LUMA: usize = 24;
pub const STD_VIDEO_AV1_MAX_NUM_POS_CHROMA: usize = 25;
pub const STD_VIDEO_VP9_NUM_REF_FRAMES: usize = 8;
pub const STD_VIDEO_VP9_REFS_PER_FRAME: usize = 3;
pub const STD_VIDEO_VP9_MAX_REF_FRAMES: usize = 4;
pub const STD_VIDEO_VP9_LOOP_FILTER_ADJUSTMENTS: usize = 2;
pub const STD_VIDEO_VP9_MAX_SEGMENTS: usize = 8;
pub const STD_VIDEO_VP9_SEG_LVL_MAX: usize = 4;
pub const STD_VIDEO_VP9_MAX_SEGMENTATION_TREE_PROBS: usize = 7;
pub const STD_VIDEO_VP9_MAX_SEGMENTATION_PRED_PROB: usize = 3;
pub const VK_MAX_VIDEO_AV1_REFERENCES_PER_FRAME_KHR: usize = 7;
pub const VK_MAX_VIDEO_VP9_REFERENCES_PER_FRAME_KHR: usize = 3;

// Standard codec enums (all 32-bit unsigned with MAX_ENUM = 0x7FFF_FFFF)
pub type StdVideoH264ChromaFormatIdc = u32;
pub const STD_VIDEO_H264_CHROMA_FORMAT_IDC_MONOCHROME: StdVideoH264ChromaFormatIdc = 0;
pub const STD_VIDEO_H264_CHROMA_FORMAT_IDC_420: StdVideoH264ChromaFormatIdc = 1;
pub const STD_VIDEO_H264_CHROMA_FORMAT_IDC_422: StdVideoH264ChromaFormatIdc = 2;
pub const STD_VIDEO_H264_CHROMA_FORMAT_IDC_444: StdVideoH264ChromaFormatIdc = 3;
pub const STD_VIDEO_H264_CHROMA_FORMAT_IDC_INVALID: StdVideoH264ChromaFormatIdc = 0x7FFFFFFF;
pub const STD_VIDEO_H264_CHROMA_FORMAT_IDC_MAX_ENUM: StdVideoH264ChromaFormatIdc = 0x7FFFFFFF;

pub type StdVideoH264ProfileIdc = u32;
pub const STD_VIDEO_H264_PROFILE_IDC_BASELINE: StdVideoH264ProfileIdc = 66;
pub const STD_VIDEO_H264_PROFILE_IDC_MAIN: StdVideoH264ProfileIdc = 77;
pub const STD_VIDEO_H264_PROFILE_IDC_HIGH: StdVideoH264ProfileIdc = 100;
pub const STD_VIDEO_H264_PROFILE_IDC_HIGH_10: StdVideoH264ProfileIdc = 110;
pub const STD_VIDEO_H264_PROFILE_IDC_HIGH_422: StdVideoH264ProfileIdc = 122;
pub const STD_VIDEO_H264_PROFILE_IDC_HIGH_444_PREDICTIVE: StdVideoH264ProfileIdc = 244;
pub const STD_VIDEO_H264_PROFILE_IDC_INVALID: StdVideoH264ProfileIdc = 0x7FFFFFFF;
pub const STD_VIDEO_H264_PROFILE_IDC_MAX_ENUM: StdVideoH264ProfileIdc = 0x7FFFFFFF;

pub type StdVideoH264LevelIdc = u32;
pub const STD_VIDEO_H264_LEVEL_IDC_1_0: StdVideoH264LevelIdc = 0;
pub const STD_VIDEO_H264_LEVEL_IDC_1_1: StdVideoH264LevelIdc = 1;
pub const STD_VIDEO_H264_LEVEL_IDC_1_2: StdVideoH264LevelIdc = 2;
pub const STD_VIDEO_H264_LEVEL_IDC_1_3: StdVideoH264LevelIdc = 3;
pub const STD_VIDEO_H264_LEVEL_IDC_2_0: StdVideoH264LevelIdc = 4;
pub const STD_VIDEO_H264_LEVEL_IDC_2_1: StdVideoH264LevelIdc = 5;
pub const STD_VIDEO_H264_LEVEL_IDC_2_2: StdVideoH264LevelIdc = 6;
pub const STD_VIDEO_H264_LEVEL_IDC_3_0: StdVideoH264LevelIdc = 7;
pub const STD_VIDEO_H264_LEVEL_IDC_3_1: StdVideoH264LevelIdc = 8;
pub const STD_VIDEO_H264_LEVEL_IDC_3_2: StdVideoH264LevelIdc = 9;
pub const STD_VIDEO_H264_LEVEL_IDC_4_0: StdVideoH264LevelIdc = 10;
pub const STD_VIDEO_H264_LEVEL_IDC_4_1: StdVideoH264LevelIdc = 11;
pub const STD_VIDEO_H264_LEVEL_IDC_4_2: StdVideoH264LevelIdc = 12;
pub const STD_VIDEO_H264_LEVEL_IDC_5_0: StdVideoH264LevelIdc = 13;
pub const STD_VIDEO_H264_LEVEL_IDC_5_1: StdVideoH264LevelIdc = 14;
pub const STD_VIDEO_H264_LEVEL_IDC_5_2: StdVideoH264LevelIdc = 15;
pub const STD_VIDEO_H264_LEVEL_IDC_6_0: StdVideoH264LevelIdc = 16;
pub const STD_VIDEO_H264_LEVEL_IDC_6_1: StdVideoH264LevelIdc = 17;
pub const STD_VIDEO_H264_LEVEL_IDC_6_2: StdVideoH264LevelIdc = 18;
pub const STD_VIDEO_H264_LEVEL_IDC_INVALID: StdVideoH264LevelIdc = 0x7FFFFFFF;
pub const STD_VIDEO_H264_LEVEL_IDC_MAX_ENUM: StdVideoH264LevelIdc = 0x7FFFFFFF;

pub type StdVideoH264PocType = u32;
pub const STD_VIDEO_H264_POC_TYPE_0: StdVideoH264PocType = 0;
pub const STD_VIDEO_H264_POC_TYPE_1: StdVideoH264PocType = 1;
pub const STD_VIDEO_H264_POC_TYPE_2: StdVideoH264PocType = 2;
pub const STD_VIDEO_H264_POC_TYPE_INVALID: StdVideoH264PocType = 0x7FFFFFFF;
pub const STD_VIDEO_H264_POC_TYPE_MAX_ENUM: StdVideoH264PocType = 0x7FFFFFFF;

pub type StdVideoH264AspectRatioIdc = u32;
pub const STD_VIDEO_H264_ASPECT_RATIO_IDC_UNSPECIFIED: StdVideoH264AspectRatioIdc = 0;
pub const STD_VIDEO_H264_ASPECT_RATIO_IDC_SQUARE: StdVideoH264AspectRatioIdc = 1;
pub const STD_VIDEO_H264_ASPECT_RATIO_IDC_12_11: StdVideoH264AspectRatioIdc = 2;
pub const STD_VIDEO_H264_ASPECT_RATIO_IDC_10_11: StdVideoH264AspectRatioIdc = 3;
pub const STD_VIDEO_H264_ASPECT_RATIO_IDC_16_11: StdVideoH264AspectRatioIdc = 4;
pub const STD_VIDEO_H264_ASPECT_RATIO_IDC_40_33: StdVideoH264AspectRatioIdc = 5;
pub const STD_VIDEO_H264_ASPECT_RATIO_IDC_24_11: StdVideoH264AspectRatioIdc = 6;
pub const STD_VIDEO_H264_ASPECT_RATIO_IDC_20_11: StdVideoH264AspectRatioIdc = 7;
pub const STD_VIDEO_H264_ASPECT_RATIO_IDC_32_11: StdVideoH264AspectRatioIdc = 8;
pub const STD_VIDEO_H264_ASPECT_RATIO_IDC_80_33: StdVideoH264AspectRatioIdc = 9;
pub const STD_VIDEO_H264_ASPECT_RATIO_IDC_18_11: StdVideoH264AspectRatioIdc = 10;
pub const STD_VIDEO_H264_ASPECT_RATIO_IDC_15_11: StdVideoH264AspectRatioIdc = 11;
pub const STD_VIDEO_H264_ASPECT_RATIO_IDC_64_33: StdVideoH264AspectRatioIdc = 12;
pub const STD_VIDEO_H264_ASPECT_RATIO_IDC_160_99: StdVideoH264AspectRatioIdc = 13;
pub const STD_VIDEO_H264_ASPECT_RATIO_IDC_4_3: StdVideoH264AspectRatioIdc = 14;
pub const STD_VIDEO_H264_ASPECT_RATIO_IDC_3_2: StdVideoH264AspectRatioIdc = 15;
pub const STD_VIDEO_H264_ASPECT_RATIO_IDC_2_1: StdVideoH264AspectRatioIdc = 16;
pub const STD_VIDEO_H264_ASPECT_RATIO_IDC_EXTENDED_SAR: StdVideoH264AspectRatioIdc = 255;
pub const STD_VIDEO_H264_ASPECT_RATIO_IDC_INVALID: StdVideoH264AspectRatioIdc = 0x7FFFFFFF;
pub const STD_VIDEO_H264_ASPECT_RATIO_IDC_MAX_ENUM: StdVideoH264AspectRatioIdc = 0x7FFFFFFF;

pub type StdVideoH264WeightedBipredIdc = u32;
pub const STD_VIDEO_H264_WEIGHTED_BIPRED_IDC_DEFAULT: StdVideoH264WeightedBipredIdc = 0;
pub const STD_VIDEO_H264_WEIGHTED_BIPRED_IDC_EXPLICIT: StdVideoH264WeightedBipredIdc = 1;
pub const STD_VIDEO_H264_WEIGHTED_BIPRED_IDC_IMPLICIT: StdVideoH264WeightedBipredIdc = 2;
pub const STD_VIDEO_H264_WEIGHTED_BIPRED_IDC_INVALID: StdVideoH264WeightedBipredIdc = 0x7FFFFFFF;
pub const STD_VIDEO_H264_WEIGHTED_BIPRED_IDC_MAX_ENUM: StdVideoH264WeightedBipredIdc = 0x7FFFFFFF;

pub type StdVideoH264ModificationOfPicNumsIdc = u32;
pub const STD_VIDEO_H264_MODIFICATION_OF_PIC_NUMS_IDC_SHORT_TERM_SUBTRACT:
    StdVideoH264ModificationOfPicNumsIdc = 0;
pub const STD_VIDEO_H264_MODIFICATION_OF_PIC_NUMS_IDC_SHORT_TERM_ADD: StdVideoH264ModificationOfPicNumsIdc =
    1;
pub const STD_VIDEO_H264_MODIFICATION_OF_PIC_NUMS_IDC_LONG_TERM: StdVideoH264ModificationOfPicNumsIdc = 2;
pub const STD_VIDEO_H264_MODIFICATION_OF_PIC_NUMS_IDC_END: StdVideoH264ModificationOfPicNumsIdc = 3;
pub const STD_VIDEO_H264_MODIFICATION_OF_PIC_NUMS_IDC_INVALID: StdVideoH264ModificationOfPicNumsIdc =
    0x7FFFFFFF;
pub const STD_VIDEO_H264_MODIFICATION_OF_PIC_NUMS_IDC_MAX_ENUM: StdVideoH264ModificationOfPicNumsIdc =
    0x7FFFFFFF;

pub type StdVideoH264MemMgmtControlOp = u32;
pub const STD_VIDEO_H264_MEM_MGMT_CONTROL_OP_END: StdVideoH264MemMgmtControlOp = 0;
pub const STD_VIDEO_H264_MEM_MGMT_CONTROL_OP_UNMARK_SHORT_TERM: StdVideoH264MemMgmtControlOp = 1;
pub const STD_VIDEO_H264_MEM_MGMT_CONTROL_OP_UNMARK_LONG_TERM: StdVideoH264MemMgmtControlOp = 2;
pub const STD_VIDEO_H264_MEM_MGMT_CONTROL_OP_MARK_LONG_TERM: StdVideoH264MemMgmtControlOp = 3;
pub const STD_VIDEO_H264_MEM_MGMT_CONTROL_OP_SET_MAX_LONG_TERM_INDEX: StdVideoH264MemMgmtControlOp = 4;
pub const STD_VIDEO_H264_MEM_MGMT_CONTROL_OP_UNMARK_ALL: StdVideoH264MemMgmtControlOp = 5;
pub const STD_VIDEO_H264_MEM_MGMT_CONTROL_OP_MARK_CURRENT_AS_LONG_TERM: StdVideoH264MemMgmtControlOp = 6;
pub const STD_VIDEO_H264_MEM_MGMT_CONTROL_OP_INVALID: StdVideoH264MemMgmtControlOp = 0x7FFFFFFF;
pub const STD_VIDEO_H264_MEM_MGMT_CONTROL_OP_MAX_ENUM: StdVideoH264MemMgmtControlOp = 0x7FFFFFFF;

pub type StdVideoH264CabacInitIdc = u32;
pub const STD_VIDEO_H264_CABAC_INIT_IDC_0: StdVideoH264CabacInitIdc = 0;
pub const STD_VIDEO_H264_CABAC_INIT_IDC_1: StdVideoH264CabacInitIdc = 1;
pub const STD_VIDEO_H264_CABAC_INIT_IDC_2: StdVideoH264CabacInitIdc = 2;
pub const STD_VIDEO_H264_CABAC_INIT_IDC_INVALID: StdVideoH264CabacInitIdc = 0x7FFFFFFF;
pub const STD_VIDEO_H264_CABAC_INIT_IDC_MAX_ENUM: StdVideoH264CabacInitIdc = 0x7FFFFFFF;

pub type StdVideoH264DisableDeblockingFilterIdc = u32;
pub const STD_VIDEO_H264_DISABLE_DEBLOCKING_FILTER_IDC_DISABLED: StdVideoH264DisableDeblockingFilterIdc = 0;
pub const STD_VIDEO_H264_DISABLE_DEBLOCKING_FILTER_IDC_ENABLED: StdVideoH264DisableDeblockingFilterIdc = 1;
pub const STD_VIDEO_H264_DISABLE_DEBLOCKING_FILTER_IDC_PARTIAL: StdVideoH264DisableDeblockingFilterIdc = 2;
pub const STD_VIDEO_H264_DISABLE_DEBLOCKING_FILTER_IDC_INVALID: StdVideoH264DisableDeblockingFilterIdc =
    0x7FFFFFFF;
pub const STD_VIDEO_H264_DISABLE_DEBLOCKING_FILTER_IDC_MAX_ENUM: StdVideoH264DisableDeblockingFilterIdc =
    0x7FFFFFFF;

pub type StdVideoH264SliceType = u32;
pub const STD_VIDEO_H264_SLICE_TYPE_P: StdVideoH264SliceType = 0;
pub const STD_VIDEO_H264_SLICE_TYPE_B: StdVideoH264SliceType = 1;
pub const STD_VIDEO_H264_SLICE_TYPE_I: StdVideoH264SliceType = 2;
pub const STD_VIDEO_H264_SLICE_TYPE_INVALID: StdVideoH264SliceType = 0x7FFFFFFF;
pub const STD_VIDEO_H264_SLICE_TYPE_MAX_ENUM: StdVideoH264SliceType = 0x7FFFFFFF;

pub type StdVideoH264PictureType = u32;
pub const STD_VIDEO_H264_PICTURE_TYPE_P: StdVideoH264PictureType = 0;
pub const STD_VIDEO_H264_PICTURE_TYPE_B: StdVideoH264PictureType = 1;
pub const STD_VIDEO_H264_PICTURE_TYPE_I: StdVideoH264PictureType = 2;
pub const STD_VIDEO_H264_PICTURE_TYPE_IDR: StdVideoH264PictureType = 5;
pub const STD_VIDEO_H264_PICTURE_TYPE_INVALID: StdVideoH264PictureType = 0x7FFFFFFF;
pub const STD_VIDEO_H264_PICTURE_TYPE_MAX_ENUM: StdVideoH264PictureType = 0x7FFFFFFF;

pub type StdVideoH264NonVclNaluType = u32;
pub const STD_VIDEO_H264_NON_VCL_NALU_TYPE_SPS: StdVideoH264NonVclNaluType = 0;
pub const STD_VIDEO_H264_NON_VCL_NALU_TYPE_PPS: StdVideoH264NonVclNaluType = 1;
pub const STD_VIDEO_H264_NON_VCL_NALU_TYPE_AUD: StdVideoH264NonVclNaluType = 2;
pub const STD_VIDEO_H264_NON_VCL_NALU_TYPE_PREFIX: StdVideoH264NonVclNaluType = 3;
pub const STD_VIDEO_H264_NON_VCL_NALU_TYPE_END_OF_SEQUENCE: StdVideoH264NonVclNaluType = 4;
pub const STD_VIDEO_H264_NON_VCL_NALU_TYPE_END_OF_STREAM: StdVideoH264NonVclNaluType = 5;
pub const STD_VIDEO_H264_NON_VCL_NALU_TYPE_PRECODED: StdVideoH264NonVclNaluType = 6;
pub const STD_VIDEO_H264_NON_VCL_NALU_TYPE_INVALID: StdVideoH264NonVclNaluType = 0x7FFFFFFF;
pub const STD_VIDEO_H264_NON_VCL_NALU_TYPE_MAX_ENUM: StdVideoH264NonVclNaluType = 0x7FFFFFFF;

pub type StdVideoDecodeH264FieldOrderCount = u32;
pub const STD_VIDEO_DECODE_H264_FIELD_ORDER_COUNT_TOP: StdVideoDecodeH264FieldOrderCount = 0;
pub const STD_VIDEO_DECODE_H264_FIELD_ORDER_COUNT_BOTTOM: StdVideoDecodeH264FieldOrderCount = 1;
pub const STD_VIDEO_DECODE_H264_FIELD_ORDER_COUNT_INVALID: StdVideoDecodeH264FieldOrderCount = 0x7FFFFFFF;
pub const STD_VIDEO_DECODE_H264_FIELD_ORDER_COUNT_MAX_ENUM: StdVideoDecodeH264FieldOrderCount = 0x7FFFFFFF;

pub type StdVideoH265ChromaFormatIdc = u32;
pub const STD_VIDEO_H265_CHROMA_FORMAT_IDC_MONOCHROME: StdVideoH265ChromaFormatIdc = 0;
pub const STD_VIDEO_H265_CHROMA_FORMAT_IDC_420: StdVideoH265ChromaFormatIdc = 1;
pub const STD_VIDEO_H265_CHROMA_FORMAT_IDC_422: StdVideoH265ChromaFormatIdc = 2;
pub const STD_VIDEO_H265_CHROMA_FORMAT_IDC_444: StdVideoH265ChromaFormatIdc = 3;
pub const STD_VIDEO_H265_CHROMA_FORMAT_IDC_INVALID: StdVideoH265ChromaFormatIdc = 0x7FFFFFFF;
pub const STD_VIDEO_H265_CHROMA_FORMAT_IDC_MAX_ENUM: StdVideoH265ChromaFormatIdc = 0x7FFFFFFF;

pub type StdVideoH265ProfileIdc = u32;
pub const STD_VIDEO_H265_PROFILE_IDC_MAIN: StdVideoH265ProfileIdc = 1;
pub const STD_VIDEO_H265_PROFILE_IDC_MAIN_10: StdVideoH265ProfileIdc = 2;
pub const STD_VIDEO_H265_PROFILE_IDC_MAIN_STILL_PICTURE: StdVideoH265ProfileIdc = 3;
pub const STD_VIDEO_H265_PROFILE_IDC_FORMAT_RANGE_EXTENSIONS: StdVideoH265ProfileIdc = 4;
pub const STD_VIDEO_H265_PROFILE_IDC_SCC_EXTENSIONS: StdVideoH265ProfileIdc = 9;
pub const STD_VIDEO_H265_PROFILE_IDC_INVALID: StdVideoH265ProfileIdc = 0x7FFFFFFF;
pub const STD_VIDEO_H265_PROFILE_IDC_MAX_ENUM: StdVideoH265ProfileIdc = 0x7FFFFFFF;

pub type StdVideoH265LevelIdc = u32;
pub const STD_VIDEO_H265_LEVEL_IDC_1_0: StdVideoH265LevelIdc = 0;
pub const STD_VIDEO_H265_LEVEL_IDC_2_0: StdVideoH265LevelIdc = 1;
pub const STD_VIDEO_H265_LEVEL_IDC_2_1: StdVideoH265LevelIdc = 2;
pub const STD_VIDEO_H265_LEVEL_IDC_3_0: StdVideoH265LevelIdc = 3;
pub const STD_VIDEO_H265_LEVEL_IDC_3_1: StdVideoH265LevelIdc = 4;
pub const STD_VIDEO_H265_LEVEL_IDC_4_0: StdVideoH265LevelIdc = 5;
pub const STD_VIDEO_H265_LEVEL_IDC_4_1: StdVideoH265LevelIdc = 6;
pub const STD_VIDEO_H265_LEVEL_IDC_5_0: StdVideoH265LevelIdc = 7;
pub const STD_VIDEO_H265_LEVEL_IDC_5_1: StdVideoH265LevelIdc = 8;
pub const STD_VIDEO_H265_LEVEL_IDC_5_2: StdVideoH265LevelIdc = 9;
pub const STD_VIDEO_H265_LEVEL_IDC_6_0: StdVideoH265LevelIdc = 10;
pub const STD_VIDEO_H265_LEVEL_IDC_6_1: StdVideoH265LevelIdc = 11;
pub const STD_VIDEO_H265_LEVEL_IDC_6_2: StdVideoH265LevelIdc = 12;
pub const STD_VIDEO_H265_LEVEL_IDC_INVALID: StdVideoH265LevelIdc = 0x7FFFFFFF;
pub const STD_VIDEO_H265_LEVEL_IDC_MAX_ENUM: StdVideoH265LevelIdc = 0x7FFFFFFF;

pub type StdVideoH265SliceType = u32;
pub const STD_VIDEO_H265_SLICE_TYPE_B: StdVideoH265SliceType = 0;
pub const STD_VIDEO_H265_SLICE_TYPE_P: StdVideoH265SliceType = 1;
pub const STD_VIDEO_H265_SLICE_TYPE_I: StdVideoH265SliceType = 2;
pub const STD_VIDEO_H265_SLICE_TYPE_INVALID: StdVideoH265SliceType = 0x7FFFFFFF;
pub const STD_VIDEO_H265_SLICE_TYPE_MAX_ENUM: StdVideoH265SliceType = 0x7FFFFFFF;

pub type StdVideoH265PictureType = u32;
pub const STD_VIDEO_H265_PICTURE_TYPE_P: StdVideoH265PictureType = 0;
pub const STD_VIDEO_H265_PICTURE_TYPE_B: StdVideoH265PictureType = 1;
pub const STD_VIDEO_H265_PICTURE_TYPE_I: StdVideoH265PictureType = 2;
pub const STD_VIDEO_H265_PICTURE_TYPE_IDR: StdVideoH265PictureType = 3;
pub const STD_VIDEO_H265_PICTURE_TYPE_INVALID: StdVideoH265PictureType = 0x7FFFFFFF;
pub const STD_VIDEO_H265_PICTURE_TYPE_MAX_ENUM: StdVideoH265PictureType = 0x7FFFFFFF;

pub type StdVideoH265AspectRatioIdc = u32;
pub const STD_VIDEO_H265_ASPECT_RATIO_IDC_UNSPECIFIED: StdVideoH265AspectRatioIdc = 0;
pub const STD_VIDEO_H265_ASPECT_RATIO_IDC_SQUARE: StdVideoH265AspectRatioIdc = 1;
pub const STD_VIDEO_H265_ASPECT_RATIO_IDC_12_11: StdVideoH265AspectRatioIdc = 2;
pub const STD_VIDEO_H265_ASPECT_RATIO_IDC_10_11: StdVideoH265AspectRatioIdc = 3;
pub const STD_VIDEO_H265_ASPECT_RATIO_IDC_16_11: StdVideoH265AspectRatioIdc = 4;
pub const STD_VIDEO_H265_ASPECT_RATIO_IDC_40_33: StdVideoH265AspectRatioIdc = 5;
pub const STD_VIDEO_H265_ASPECT_RATIO_IDC_24_11: StdVideoH265AspectRatioIdc = 6;
pub const STD_VIDEO_H265_ASPECT_RATIO_IDC_20_11: StdVideoH265AspectRatioIdc = 7;
pub const STD_VIDEO_H265_ASPECT_RATIO_IDC_32_11: StdVideoH265AspectRatioIdc = 8;
pub const STD_VIDEO_H265_ASPECT_RATIO_IDC_80_33: StdVideoH265AspectRatioIdc = 9;
pub const STD_VIDEO_H265_ASPECT_RATIO_IDC_18_11: StdVideoH265AspectRatioIdc = 10;
pub const STD_VIDEO_H265_ASPECT_RATIO_IDC_15_11: StdVideoH265AspectRatioIdc = 11;
pub const STD_VIDEO_H265_ASPECT_RATIO_IDC_64_33: StdVideoH265AspectRatioIdc = 12;
pub const STD_VIDEO_H265_ASPECT_RATIO_IDC_160_99: StdVideoH265AspectRatioIdc = 13;
pub const STD_VIDEO_H265_ASPECT_RATIO_IDC_4_3: StdVideoH265AspectRatioIdc = 14;
pub const STD_VIDEO_H265_ASPECT_RATIO_IDC_3_2: StdVideoH265AspectRatioIdc = 15;
pub const STD_VIDEO_H265_ASPECT_RATIO_IDC_2_1: StdVideoH265AspectRatioIdc = 16;
pub const STD_VIDEO_H265_ASPECT_RATIO_IDC_EXTENDED_SAR: StdVideoH265AspectRatioIdc = 255;
pub const STD_VIDEO_H265_ASPECT_RATIO_IDC_INVALID: StdVideoH265AspectRatioIdc = 0x7FFFFFFF;
pub const STD_VIDEO_H265_ASPECT_RATIO_IDC_MAX_ENUM: StdVideoH265AspectRatioIdc = 0x7FFFFFFF;

pub type StdVideoAV1Profile = u32;
pub const STD_VIDEO_AV1_PROFILE_MAIN: StdVideoAV1Profile = 0;
pub const STD_VIDEO_AV1_PROFILE_HIGH: StdVideoAV1Profile = 1;
pub const STD_VIDEO_AV1_PROFILE_PROFESSIONAL: StdVideoAV1Profile = 2;
pub const STD_VIDEO_AV1_PROFILE_INVALID: StdVideoAV1Profile = 0x7FFFFFFF;
pub const STD_VIDEO_AV1_PROFILE_MAX_ENUM: StdVideoAV1Profile = 0x7FFFFFFF;

pub type StdVideoAV1Level = u32;
pub const STD_VIDEO_AV1_LEVEL_2_0: StdVideoAV1Level = 0;
pub const STD_VIDEO_AV1_LEVEL_2_1: StdVideoAV1Level = 1;
pub const STD_VIDEO_AV1_LEVEL_2_2: StdVideoAV1Level = 2;
pub const STD_VIDEO_AV1_LEVEL_2_3: StdVideoAV1Level = 3;
pub const STD_VIDEO_AV1_LEVEL_3_0: StdVideoAV1Level = 4;
pub const STD_VIDEO_AV1_LEVEL_3_1: StdVideoAV1Level = 5;
pub const STD_VIDEO_AV1_LEVEL_3_2: StdVideoAV1Level = 6;
pub const STD_VIDEO_AV1_LEVEL_3_3: StdVideoAV1Level = 7;
pub const STD_VIDEO_AV1_LEVEL_4_0: StdVideoAV1Level = 8;
pub const STD_VIDEO_AV1_LEVEL_4_1: StdVideoAV1Level = 9;
pub const STD_VIDEO_AV1_LEVEL_4_2: StdVideoAV1Level = 10;
pub const STD_VIDEO_AV1_LEVEL_4_3: StdVideoAV1Level = 11;
pub const STD_VIDEO_AV1_LEVEL_5_0: StdVideoAV1Level = 12;
pub const STD_VIDEO_AV1_LEVEL_5_1: StdVideoAV1Level = 13;
pub const STD_VIDEO_AV1_LEVEL_5_2: StdVideoAV1Level = 14;
pub const STD_VIDEO_AV1_LEVEL_5_3: StdVideoAV1Level = 15;
pub const STD_VIDEO_AV1_LEVEL_6_0: StdVideoAV1Level = 16;
pub const STD_VIDEO_AV1_LEVEL_6_1: StdVideoAV1Level = 17;
pub const STD_VIDEO_AV1_LEVEL_6_2: StdVideoAV1Level = 18;
pub const STD_VIDEO_AV1_LEVEL_6_3: StdVideoAV1Level = 19;
pub const STD_VIDEO_AV1_LEVEL_7_0: StdVideoAV1Level = 20;
pub const STD_VIDEO_AV1_LEVEL_7_1: StdVideoAV1Level = 21;
pub const STD_VIDEO_AV1_LEVEL_7_2: StdVideoAV1Level = 22;
pub const STD_VIDEO_AV1_LEVEL_7_3: StdVideoAV1Level = 23;
pub const STD_VIDEO_AV1_LEVEL_INVALID: StdVideoAV1Level = 0x7FFFFFFF;
pub const STD_VIDEO_AV1_LEVEL_MAX_ENUM: StdVideoAV1Level = 0x7FFFFFFF;

pub type StdVideoAV1FrameType = u32;
pub const STD_VIDEO_AV1_FRAME_TYPE_KEY: StdVideoAV1FrameType = 0;
pub const STD_VIDEO_AV1_FRAME_TYPE_INTER: StdVideoAV1FrameType = 1;
pub const STD_VIDEO_AV1_FRAME_TYPE_INTRA_ONLY: StdVideoAV1FrameType = 2;
pub const STD_VIDEO_AV1_FRAME_TYPE_SWITCH: StdVideoAV1FrameType = 3;
pub const STD_VIDEO_AV1_FRAME_TYPE_INVALID: StdVideoAV1FrameType = 0x7FFFFFFF;
pub const STD_VIDEO_AV1_FRAME_TYPE_MAX_ENUM: StdVideoAV1FrameType = 0x7FFFFFFF;

pub type StdVideoAV1ReferenceName = u32;
pub const STD_VIDEO_AV1_REFERENCE_NAME_INTRA_FRAME: StdVideoAV1ReferenceName = 0;
pub const STD_VIDEO_AV1_REFERENCE_NAME_LAST_FRAME: StdVideoAV1ReferenceName = 1;
pub const STD_VIDEO_AV1_REFERENCE_NAME_LAST2_FRAME: StdVideoAV1ReferenceName = 2;
pub const STD_VIDEO_AV1_REFERENCE_NAME_LAST3_FRAME: StdVideoAV1ReferenceName = 3;
pub const STD_VIDEO_AV1_REFERENCE_NAME_GOLDEN_FRAME: StdVideoAV1ReferenceName = 4;
pub const STD_VIDEO_AV1_REFERENCE_NAME_BWDREF_FRAME: StdVideoAV1ReferenceName = 5;
pub const STD_VIDEO_AV1_REFERENCE_NAME_ALTREF2_FRAME: StdVideoAV1ReferenceName = 6;
pub const STD_VIDEO_AV1_REFERENCE_NAME_ALTREF_FRAME: StdVideoAV1ReferenceName = 7;
pub const STD_VIDEO_AV1_REFERENCE_NAME_INVALID: StdVideoAV1ReferenceName = 0x7FFFFFFF;
pub const STD_VIDEO_AV1_REFERENCE_NAME_MAX_ENUM: StdVideoAV1ReferenceName = 0x7FFFFFFF;

pub type StdVideoAV1InterpolationFilter = u32;
pub const STD_VIDEO_AV1_INTERPOLATION_FILTER_EIGHTTAP: StdVideoAV1InterpolationFilter = 0;
pub const STD_VIDEO_AV1_INTERPOLATION_FILTER_EIGHTTAP_SMOOTH: StdVideoAV1InterpolationFilter = 1;
pub const STD_VIDEO_AV1_INTERPOLATION_FILTER_EIGHTTAP_SHARP: StdVideoAV1InterpolationFilter = 2;
pub const STD_VIDEO_AV1_INTERPOLATION_FILTER_BILINEAR: StdVideoAV1InterpolationFilter = 3;
pub const STD_VIDEO_AV1_INTERPOLATION_FILTER_SWITCHABLE: StdVideoAV1InterpolationFilter = 4;
pub const STD_VIDEO_AV1_INTERPOLATION_FILTER_INVALID: StdVideoAV1InterpolationFilter = 0x7FFFFFFF;
pub const STD_VIDEO_AV1_INTERPOLATION_FILTER_MAX_ENUM: StdVideoAV1InterpolationFilter = 0x7FFFFFFF;

pub type StdVideoAV1TxMode = u32;
pub const STD_VIDEO_AV1_TX_MODE_ONLY_4X4: StdVideoAV1TxMode = 0;
pub const STD_VIDEO_AV1_TX_MODE_LARGEST: StdVideoAV1TxMode = 1;
pub const STD_VIDEO_AV1_TX_MODE_SELECT: StdVideoAV1TxMode = 2;
pub const STD_VIDEO_AV1_TX_MODE_INVALID: StdVideoAV1TxMode = 0x7FFFFFFF;
pub const STD_VIDEO_AV1_TX_MODE_MAX_ENUM: StdVideoAV1TxMode = 0x7FFFFFFF;

pub type StdVideoAV1FrameRestorationType = u32;
pub const STD_VIDEO_AV1_FRAME_RESTORATION_TYPE_NONE: StdVideoAV1FrameRestorationType = 0;
pub const STD_VIDEO_AV1_FRAME_RESTORATION_TYPE_WIENER: StdVideoAV1FrameRestorationType = 1;
pub const STD_VIDEO_AV1_FRAME_RESTORATION_TYPE_SGRPROJ: StdVideoAV1FrameRestorationType = 2;
pub const STD_VIDEO_AV1_FRAME_RESTORATION_TYPE_SWITCHABLE: StdVideoAV1FrameRestorationType = 3;
pub const STD_VIDEO_AV1_FRAME_RESTORATION_TYPE_INVALID: StdVideoAV1FrameRestorationType = 0x7FFFFFFF;
pub const STD_VIDEO_AV1_FRAME_RESTORATION_TYPE_MAX_ENUM: StdVideoAV1FrameRestorationType = 0x7FFFFFFF;

pub type StdVideoAV1ColorPrimaries = u32;
pub const STD_VIDEO_AV1_COLOR_PRIMARIES_BT_709: StdVideoAV1ColorPrimaries = 1;
pub const STD_VIDEO_AV1_COLOR_PRIMARIES_UNSPECIFIED: StdVideoAV1ColorPrimaries = 2;
pub const STD_VIDEO_AV1_COLOR_PRIMARIES_BT_470_M: StdVideoAV1ColorPrimaries = 4;
pub const STD_VIDEO_AV1_COLOR_PRIMARIES_BT_470_B_G: StdVideoAV1ColorPrimaries = 5;
pub const STD_VIDEO_AV1_COLOR_PRIMARIES_BT_601: StdVideoAV1ColorPrimaries = 6;
pub const STD_VIDEO_AV1_COLOR_PRIMARIES_SMPTE_240: StdVideoAV1ColorPrimaries = 7;
pub const STD_VIDEO_AV1_COLOR_PRIMARIES_GENERIC_FILM: StdVideoAV1ColorPrimaries = 8;
pub const STD_VIDEO_AV1_COLOR_PRIMARIES_BT_2020: StdVideoAV1ColorPrimaries = 9;
pub const STD_VIDEO_AV1_COLOR_PRIMARIES_XYZ: StdVideoAV1ColorPrimaries = 10;
pub const STD_VIDEO_AV1_COLOR_PRIMARIES_SMPTE_431: StdVideoAV1ColorPrimaries = 11;
pub const STD_VIDEO_AV1_COLOR_PRIMARIES_SMPTE_432: StdVideoAV1ColorPrimaries = 12;
pub const STD_VIDEO_AV1_COLOR_PRIMARIES_EBU_3213: StdVideoAV1ColorPrimaries = 22;
pub const STD_VIDEO_AV1_COLOR_PRIMARIES_INVALID: StdVideoAV1ColorPrimaries = 0x7FFFFFFF;
pub const STD_VIDEO_AV1_COLOR_PRIMARIES_BT_UNSPECIFIED: StdVideoAV1ColorPrimaries =
    STD_VIDEO_AV1_COLOR_PRIMARIES_UNSPECIFIED;
pub const STD_VIDEO_AV1_COLOR_PRIMARIES_MAX_ENUM: StdVideoAV1ColorPrimaries = 0x7FFFFFFF;

pub type StdVideoAV1TransferCharacteristics = u32;
pub const STD_VIDEO_AV1_TRANSFER_CHARACTERISTICS_RESERVED_0: StdVideoAV1TransferCharacteristics = 0;
pub const STD_VIDEO_AV1_TRANSFER_CHARACTERISTICS_BT_709: StdVideoAV1TransferCharacteristics = 1;
pub const STD_VIDEO_AV1_TRANSFER_CHARACTERISTICS_UNSPECIFIED: StdVideoAV1TransferCharacteristics = 2;
pub const STD_VIDEO_AV1_TRANSFER_CHARACTERISTICS_RESERVED_3: StdVideoAV1TransferCharacteristics = 3;
pub const STD_VIDEO_AV1_TRANSFER_CHARACTERISTICS_BT_470_M: StdVideoAV1TransferCharacteristics = 4;
pub const STD_VIDEO_AV1_TRANSFER_CHARACTERISTICS_BT_470_B_G: StdVideoAV1TransferCharacteristics = 5;
pub const STD_VIDEO_AV1_TRANSFER_CHARACTERISTICS_BT_601: StdVideoAV1TransferCharacteristics = 6;
pub const STD_VIDEO_AV1_TRANSFER_CHARACTERISTICS_SMPTE_240: StdVideoAV1TransferCharacteristics = 7;
pub const STD_VIDEO_AV1_TRANSFER_CHARACTERISTICS_LINEAR: StdVideoAV1TransferCharacteristics = 8;
pub const STD_VIDEO_AV1_TRANSFER_CHARACTERISTICS_LOG_100: StdVideoAV1TransferCharacteristics = 9;
pub const STD_VIDEO_AV1_TRANSFER_CHARACTERISTICS_LOG_100_SQRT10: StdVideoAV1TransferCharacteristics = 10;
pub const STD_VIDEO_AV1_TRANSFER_CHARACTERISTICS_IEC_61966: StdVideoAV1TransferCharacteristics = 11;
pub const STD_VIDEO_AV1_TRANSFER_CHARACTERISTICS_BT_1361: StdVideoAV1TransferCharacteristics = 12;
pub const STD_VIDEO_AV1_TRANSFER_CHARACTERISTICS_SRGB: StdVideoAV1TransferCharacteristics = 13;
pub const STD_VIDEO_AV1_TRANSFER_CHARACTERISTICS_BT_2020_10_BIT: StdVideoAV1TransferCharacteristics = 14;
pub const STD_VIDEO_AV1_TRANSFER_CHARACTERISTICS_BT_2020_12_BIT: StdVideoAV1TransferCharacteristics = 15;
pub const STD_VIDEO_AV1_TRANSFER_CHARACTERISTICS_SMPTE_2084: StdVideoAV1TransferCharacteristics = 16;
pub const STD_VIDEO_AV1_TRANSFER_CHARACTERISTICS_SMPTE_428: StdVideoAV1TransferCharacteristics = 17;
pub const STD_VIDEO_AV1_TRANSFER_CHARACTERISTICS_HLG: StdVideoAV1TransferCharacteristics = 18;
pub const STD_VIDEO_AV1_TRANSFER_CHARACTERISTICS_INVALID: StdVideoAV1TransferCharacteristics = 0x7FFFFFFF;
pub const STD_VIDEO_AV1_TRANSFER_CHARACTERISTICS_MAX_ENUM: StdVideoAV1TransferCharacteristics = 0x7FFFFFFF;

pub type StdVideoAV1MatrixCoefficients = u32;
pub const STD_VIDEO_AV1_MATRIX_COEFFICIENTS_IDENTITY: StdVideoAV1MatrixCoefficients = 0;
pub const STD_VIDEO_AV1_MATRIX_COEFFICIENTS_BT_709: StdVideoAV1MatrixCoefficients = 1;
pub const STD_VIDEO_AV1_MATRIX_COEFFICIENTS_UNSPECIFIED: StdVideoAV1MatrixCoefficients = 2;
pub const STD_VIDEO_AV1_MATRIX_COEFFICIENTS_RESERVED_3: StdVideoAV1MatrixCoefficients = 3;
pub const STD_VIDEO_AV1_MATRIX_COEFFICIENTS_FCC: StdVideoAV1MatrixCoefficients = 4;
pub const STD_VIDEO_AV1_MATRIX_COEFFICIENTS_BT_470_B_G: StdVideoAV1MatrixCoefficients = 5;
pub const STD_VIDEO_AV1_MATRIX_COEFFICIENTS_BT_601: StdVideoAV1MatrixCoefficients = 6;
pub const STD_VIDEO_AV1_MATRIX_COEFFICIENTS_SMPTE_240: StdVideoAV1MatrixCoefficients = 7;
pub const STD_VIDEO_AV1_MATRIX_COEFFICIENTS_SMPTE_YCGCO: StdVideoAV1MatrixCoefficients = 8;
pub const STD_VIDEO_AV1_MATRIX_COEFFICIENTS_BT_2020_NCL: StdVideoAV1MatrixCoefficients = 9;
pub const STD_VIDEO_AV1_MATRIX_COEFFICIENTS_BT_2020_CL: StdVideoAV1MatrixCoefficients = 10;
pub const STD_VIDEO_AV1_MATRIX_COEFFICIENTS_SMPTE_2085: StdVideoAV1MatrixCoefficients = 11;
pub const STD_VIDEO_AV1_MATRIX_COEFFICIENTS_CHROMAT_NCL: StdVideoAV1MatrixCoefficients = 12;
pub const STD_VIDEO_AV1_MATRIX_COEFFICIENTS_CHROMAT_CL: StdVideoAV1MatrixCoefficients = 13;
pub const STD_VIDEO_AV1_MATRIX_COEFFICIENTS_ICTCP: StdVideoAV1MatrixCoefficients = 14;
pub const STD_VIDEO_AV1_MATRIX_COEFFICIENTS_INVALID: StdVideoAV1MatrixCoefficients = 0x7FFFFFFF;
pub const STD_VIDEO_AV1_MATRIX_COEFFICIENTS_MAX_ENUM: StdVideoAV1MatrixCoefficients = 0x7FFFFFFF;

pub type StdVideoAV1ChromaSamplePosition = u32;
pub const STD_VIDEO_AV1_CHROMA_SAMPLE_POSITION_UNKNOWN: StdVideoAV1ChromaSamplePosition = 0;
pub const STD_VIDEO_AV1_CHROMA_SAMPLE_POSITION_VERTICAL: StdVideoAV1ChromaSamplePosition = 1;
pub const STD_VIDEO_AV1_CHROMA_SAMPLE_POSITION_COLOCATED: StdVideoAV1ChromaSamplePosition = 2;
pub const STD_VIDEO_AV1_CHROMA_SAMPLE_POSITION_RESERVED: StdVideoAV1ChromaSamplePosition = 3;
pub const STD_VIDEO_AV1_CHROMA_SAMPLE_POSITION_INVALID: StdVideoAV1ChromaSamplePosition = 0x7FFFFFFF;
pub const STD_VIDEO_AV1_CHROMA_SAMPLE_POSITION_MAX_ENUM: StdVideoAV1ChromaSamplePosition = 0x7FFFFFFF;

pub type StdVideoVP9Profile = u32;
pub const STD_VIDEO_VP9_PROFILE_0: StdVideoVP9Profile = 0;
pub const STD_VIDEO_VP9_PROFILE_1: StdVideoVP9Profile = 1;
pub const STD_VIDEO_VP9_PROFILE_2: StdVideoVP9Profile = 2;
pub const STD_VIDEO_VP9_PROFILE_3: StdVideoVP9Profile = 3;
pub const STD_VIDEO_VP9_PROFILE_INVALID: StdVideoVP9Profile = 0x7FFFFFFF;
pub const STD_VIDEO_VP9_PROFILE_MAX_ENUM: StdVideoVP9Profile = 0x7FFFFFFF;

pub type StdVideoVP9Level = u32;
pub const STD_VIDEO_VP9_LEVEL_1_0: StdVideoVP9Level = 0;
pub const STD_VIDEO_VP9_LEVEL_1_1: StdVideoVP9Level = 1;
pub const STD_VIDEO_VP9_LEVEL_2_0: StdVideoVP9Level = 2;
pub const STD_VIDEO_VP9_LEVEL_2_1: StdVideoVP9Level = 3;
pub const STD_VIDEO_VP9_LEVEL_3_0: StdVideoVP9Level = 4;
pub const STD_VIDEO_VP9_LEVEL_3_1: StdVideoVP9Level = 5;
pub const STD_VIDEO_VP9_LEVEL_4_0: StdVideoVP9Level = 6;
pub const STD_VIDEO_VP9_LEVEL_4_1: StdVideoVP9Level = 7;
pub const STD_VIDEO_VP9_LEVEL_5_0: StdVideoVP9Level = 8;
pub const STD_VIDEO_VP9_LEVEL_5_1: StdVideoVP9Level = 9;
pub const STD_VIDEO_VP9_LEVEL_5_2: StdVideoVP9Level = 10;
pub const STD_VIDEO_VP9_LEVEL_6_0: StdVideoVP9Level = 11;
pub const STD_VIDEO_VP9_LEVEL_6_1: StdVideoVP9Level = 12;
pub const STD_VIDEO_VP9_LEVEL_6_2: StdVideoVP9Level = 13;
pub const STD_VIDEO_VP9_LEVEL_INVALID: StdVideoVP9Level = 0x7FFFFFFF;
pub const STD_VIDEO_VP9_LEVEL_MAX_ENUM: StdVideoVP9Level = 0x7FFFFFFF;

pub type StdVideoVP9FrameType = u32;
pub const STD_VIDEO_VP9_FRAME_TYPE_KEY: StdVideoVP9FrameType = 0;
pub const STD_VIDEO_VP9_FRAME_TYPE_NON_KEY: StdVideoVP9FrameType = 1;
pub const STD_VIDEO_VP9_FRAME_TYPE_INVALID: StdVideoVP9FrameType = 0x7FFFFFFF;
pub const STD_VIDEO_VP9_FRAME_TYPE_MAX_ENUM: StdVideoVP9FrameType = 0x7FFFFFFF;

pub type StdVideoVP9ReferenceName = u32;
pub const STD_VIDEO_VP9_REFERENCE_NAME_INTRA_FRAME: StdVideoVP9ReferenceName = 0;
pub const STD_VIDEO_VP9_REFERENCE_NAME_LAST_FRAME: StdVideoVP9ReferenceName = 1;
pub const STD_VIDEO_VP9_REFERENCE_NAME_GOLDEN_FRAME: StdVideoVP9ReferenceName = 2;
pub const STD_VIDEO_VP9_REFERENCE_NAME_ALTREF_FRAME: StdVideoVP9ReferenceName = 3;
pub const STD_VIDEO_VP9_REFERENCE_NAME_INVALID: StdVideoVP9ReferenceName = 0x7FFFFFFF;
pub const STD_VIDEO_VP9_REFERENCE_NAME_MAX_ENUM: StdVideoVP9ReferenceName = 0x7FFFFFFF;

pub type StdVideoVP9InterpolationFilter = u32;
pub const STD_VIDEO_VP9_INTERPOLATION_FILTER_EIGHTTAP: StdVideoVP9InterpolationFilter = 0;
pub const STD_VIDEO_VP9_INTERPOLATION_FILTER_EIGHTTAP_SMOOTH: StdVideoVP9InterpolationFilter = 1;
pub const STD_VIDEO_VP9_INTERPOLATION_FILTER_EIGHTTAP_SHARP: StdVideoVP9InterpolationFilter = 2;
pub const STD_VIDEO_VP9_INTERPOLATION_FILTER_BILINEAR: StdVideoVP9InterpolationFilter = 3;
pub const STD_VIDEO_VP9_INTERPOLATION_FILTER_SWITCHABLE: StdVideoVP9InterpolationFilter = 4;
pub const STD_VIDEO_VP9_INTERPOLATION_FILTER_INVALID: StdVideoVP9InterpolationFilter = 0x7FFFFFFF;
pub const STD_VIDEO_VP9_INTERPOLATION_FILTER_MAX_ENUM: StdVideoVP9InterpolationFilter = 0x7FFFFFFF;

pub type StdVideoVP9ColorSpace = u32;
pub const STD_VIDEO_VP9_COLOR_SPACE_UNKNOWN: StdVideoVP9ColorSpace = 0;
pub const STD_VIDEO_VP9_COLOR_SPACE_BT_601: StdVideoVP9ColorSpace = 1;
pub const STD_VIDEO_VP9_COLOR_SPACE_BT_709: StdVideoVP9ColorSpace = 2;
pub const STD_VIDEO_VP9_COLOR_SPACE_SMPTE_170: StdVideoVP9ColorSpace = 3;
pub const STD_VIDEO_VP9_COLOR_SPACE_SMPTE_240: StdVideoVP9ColorSpace = 4;
pub const STD_VIDEO_VP9_COLOR_SPACE_BT_2020: StdVideoVP9ColorSpace = 5;
pub const STD_VIDEO_VP9_COLOR_SPACE_RESERVED: StdVideoVP9ColorSpace = 6;
pub const STD_VIDEO_VP9_COLOR_SPACE_RGB: StdVideoVP9ColorSpace = 7;
pub const STD_VIDEO_VP9_COLOR_SPACE_INVALID: StdVideoVP9ColorSpace = 0x7FFFFFFF;
pub const STD_VIDEO_VP9_COLOR_SPACE_MAX_ENUM: StdVideoVP9ColorSpace = 0x7FFFFFFF;

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdVideoH264SpsVuiFlags(pub u32);
impl StdVideoH264SpsVuiFlags {
    #[inline]
    pub const fn with_aspect_ratio_info_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000001u32) | (v as u32))
    }
    #[inline]
    pub const fn aspect_ratio_info_present_flag(self) -> bool {
        (self.0 & 0x00000001u32) != 0
    }
    #[inline]
    pub const fn with_overscan_info_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000002u32) | ((v as u32) << 1))
    }
    #[inline]
    pub const fn overscan_info_present_flag(self) -> bool {
        (self.0 & 0x00000002u32) != 0
    }
    #[inline]
    pub const fn with_overscan_appropriate_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000004u32) | ((v as u32) << 2))
    }
    #[inline]
    pub const fn overscan_appropriate_flag(self) -> bool {
        (self.0 & 0x00000004u32) != 0
    }
    #[inline]
    pub const fn with_video_signal_type_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000008u32) | ((v as u32) << 3))
    }
    #[inline]
    pub const fn video_signal_type_present_flag(self) -> bool {
        (self.0 & 0x00000008u32) != 0
    }
    #[inline]
    pub const fn with_video_full_range_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000010u32) | ((v as u32) << 4))
    }
    #[inline]
    pub const fn video_full_range_flag(self) -> bool {
        (self.0 & 0x00000010u32) != 0
    }
    #[inline]
    pub const fn with_color_description_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000020u32) | ((v as u32) << 5))
    }
    #[inline]
    pub const fn color_description_present_flag(self) -> bool {
        (self.0 & 0x00000020u32) != 0
    }
    #[inline]
    pub const fn with_chroma_loc_info_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000040u32) | ((v as u32) << 6))
    }
    #[inline]
    pub const fn chroma_loc_info_present_flag(self) -> bool {
        (self.0 & 0x00000040u32) != 0
    }
    #[inline]
    pub const fn with_timing_info_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000080u32) | ((v as u32) << 7))
    }
    #[inline]
    pub const fn timing_info_present_flag(self) -> bool {
        (self.0 & 0x00000080u32) != 0
    }
    #[inline]
    pub const fn with_fixed_frame_rate_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000100u32) | ((v as u32) << 8))
    }
    #[inline]
    pub const fn fixed_frame_rate_flag(self) -> bool {
        (self.0 & 0x00000100u32) != 0
    }
    #[inline]
    pub const fn with_bitstream_restriction_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000200u32) | ((v as u32) << 9))
    }
    #[inline]
    pub const fn bitstream_restriction_flag(self) -> bool {
        (self.0 & 0x00000200u32) != 0
    }
    #[inline]
    pub const fn with_nal_hrd_parameters_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000400u32) | ((v as u32) << 10))
    }
    #[inline]
    pub const fn nal_hrd_parameters_present_flag(self) -> bool {
        (self.0 & 0x00000400u32) != 0
    }
    #[inline]
    pub const fn with_vcl_hrd_parameters_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000800u32) | ((v as u32) << 11))
    }
    #[inline]
    pub const fn vcl_hrd_parameters_present_flag(self) -> bool {
        (self.0 & 0x00000800u32) != 0
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoH264SpsVuiFlags>() == 4);
    assert!(::core::mem::align_of::<StdVideoH264SpsVuiFlags>() == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoH264HrdParameters {
    pub cpb_cnt_minus1: u8,
    pub bit_rate_scale: u8,
    pub cpb_size_scale: u8,
    pub reserved1: u8,
    pub bit_rate_value_minus1: [u32; STD_VIDEO_H264_CPB_CNT_LIST_SIZE],
    pub cpb_size_value_minus1: [u32; STD_VIDEO_H264_CPB_CNT_LIST_SIZE],
    pub cbr_flag: [u8; STD_VIDEO_H264_CPB_CNT_LIST_SIZE],
    pub initial_cpb_removal_delay_length_minus1: u32,
    pub cpb_removal_delay_length_minus1: u32,
    pub dpb_output_delay_length_minus1: u32,
    pub time_offset_length: u32,
}
impl Default for StdVideoH264HrdParameters {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoH264HrdParameters>() == 308);
    assert!(::core::mem::align_of::<StdVideoH264HrdParameters>() == 4);
    assert!(::core::mem::offset_of!(StdVideoH264HrdParameters, cpb_cnt_minus1) == 0);
    assert!(::core::mem::offset_of!(StdVideoH264HrdParameters, bit_rate_scale) == 1);
    assert!(::core::mem::offset_of!(StdVideoH264HrdParameters, cpb_size_scale) == 2);
    assert!(::core::mem::offset_of!(StdVideoH264HrdParameters, reserved1) == 3);
    assert!(::core::mem::offset_of!(StdVideoH264HrdParameters, bit_rate_value_minus1) == 4);
    assert!(::core::mem::offset_of!(StdVideoH264HrdParameters, cpb_size_value_minus1) == 132);
    assert!(::core::mem::offset_of!(StdVideoH264HrdParameters, cbr_flag) == 260);
    assert!(
        ::core::mem::offset_of!(StdVideoH264HrdParameters, initial_cpb_removal_delay_length_minus1) == 292
    );
    assert!(::core::mem::offset_of!(StdVideoH264HrdParameters, cpb_removal_delay_length_minus1) == 296);
    assert!(::core::mem::offset_of!(StdVideoH264HrdParameters, dpb_output_delay_length_minus1) == 300);
    assert!(::core::mem::offset_of!(StdVideoH264HrdParameters, time_offset_length) == 304);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoH264SequenceParameterSetVui {
    pub flags: StdVideoH264SpsVuiFlags,
    pub aspect_ratio_idc: StdVideoH264AspectRatioIdc,
    pub sar_width: u16,
    pub sar_height: u16,
    pub video_format: u8,
    pub colour_primaries: u8,
    pub transfer_characteristics: u8,
    pub matrix_coefficients: u8,
    pub num_units_in_tick: u32,
    pub time_scale: u32,
    pub max_num_reorder_frames: u8,
    pub max_dec_frame_buffering: u8,
    pub chroma_sample_loc_type_top_field: u8,
    pub chroma_sample_loc_type_bottom_field: u8,
    pub reserved1: u32,
    pub pHrdParameters: *const StdVideoH264HrdParameters,
}
impl Default for StdVideoH264SequenceParameterSetVui {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoH264SequenceParameterSetVui>() == 40);
    assert!(::core::mem::align_of::<StdVideoH264SequenceParameterSetVui>() == 8);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSetVui, flags) == 0);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSetVui, aspect_ratio_idc) == 4);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSetVui, sar_width) == 8);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSetVui, sar_height) == 10);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSetVui, video_format) == 12);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSetVui, colour_primaries) == 13);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSetVui, transfer_characteristics) == 14);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSetVui, matrix_coefficients) == 15);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSetVui, num_units_in_tick) == 16);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSetVui, time_scale) == 20);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSetVui, max_num_reorder_frames) == 24);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSetVui, max_dec_frame_buffering) == 25);
    assert!(
        ::core::mem::offset_of!(StdVideoH264SequenceParameterSetVui, chroma_sample_loc_type_top_field) == 26
    );
    assert!(
        ::core::mem::offset_of!(StdVideoH264SequenceParameterSetVui, chroma_sample_loc_type_bottom_field)
            == 27
    );
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSetVui, reserved1) == 28);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSetVui, pHrdParameters) == 32);
};

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdVideoH264SpsFlags(pub u32);
impl StdVideoH264SpsFlags {
    #[inline]
    pub const fn with_constraint_set0_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000001u32) | (v as u32))
    }
    #[inline]
    pub const fn constraint_set0_flag(self) -> bool {
        (self.0 & 0x00000001u32) != 0
    }
    #[inline]
    pub const fn with_constraint_set1_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000002u32) | ((v as u32) << 1))
    }
    #[inline]
    pub const fn constraint_set1_flag(self) -> bool {
        (self.0 & 0x00000002u32) != 0
    }
    #[inline]
    pub const fn with_constraint_set2_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000004u32) | ((v as u32) << 2))
    }
    #[inline]
    pub const fn constraint_set2_flag(self) -> bool {
        (self.0 & 0x00000004u32) != 0
    }
    #[inline]
    pub const fn with_constraint_set3_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000008u32) | ((v as u32) << 3))
    }
    #[inline]
    pub const fn constraint_set3_flag(self) -> bool {
        (self.0 & 0x00000008u32) != 0
    }
    #[inline]
    pub const fn with_constraint_set4_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000010u32) | ((v as u32) << 4))
    }
    #[inline]
    pub const fn constraint_set4_flag(self) -> bool {
        (self.0 & 0x00000010u32) != 0
    }
    #[inline]
    pub const fn with_constraint_set5_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000020u32) | ((v as u32) << 5))
    }
    #[inline]
    pub const fn constraint_set5_flag(self) -> bool {
        (self.0 & 0x00000020u32) != 0
    }
    #[inline]
    pub const fn with_direct_8x8_inference_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000040u32) | ((v as u32) << 6))
    }
    #[inline]
    pub const fn direct_8x8_inference_flag(self) -> bool {
        (self.0 & 0x00000040u32) != 0
    }
    #[inline]
    pub const fn with_mb_adaptive_frame_field_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000080u32) | ((v as u32) << 7))
    }
    #[inline]
    pub const fn mb_adaptive_frame_field_flag(self) -> bool {
        (self.0 & 0x00000080u32) != 0
    }
    #[inline]
    pub const fn with_frame_mbs_only_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000100u32) | ((v as u32) << 8))
    }
    #[inline]
    pub const fn frame_mbs_only_flag(self) -> bool {
        (self.0 & 0x00000100u32) != 0
    }
    #[inline]
    pub const fn with_delta_pic_order_always_zero_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000200u32) | ((v as u32) << 9))
    }
    #[inline]
    pub const fn delta_pic_order_always_zero_flag(self) -> bool {
        (self.0 & 0x00000200u32) != 0
    }
    #[inline]
    pub const fn with_separate_colour_plane_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000400u32) | ((v as u32) << 10))
    }
    #[inline]
    pub const fn separate_colour_plane_flag(self) -> bool {
        (self.0 & 0x00000400u32) != 0
    }
    #[inline]
    pub const fn with_gaps_in_frame_num_value_allowed_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000800u32) | ((v as u32) << 11))
    }
    #[inline]
    pub const fn gaps_in_frame_num_value_allowed_flag(self) -> bool {
        (self.0 & 0x00000800u32) != 0
    }
    #[inline]
    pub const fn with_qpprime_y_zero_transform_bypass_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00001000u32) | ((v as u32) << 12))
    }
    #[inline]
    pub const fn qpprime_y_zero_transform_bypass_flag(self) -> bool {
        (self.0 & 0x00001000u32) != 0
    }
    #[inline]
    pub const fn with_frame_cropping_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00002000u32) | ((v as u32) << 13))
    }
    #[inline]
    pub const fn frame_cropping_flag(self) -> bool {
        (self.0 & 0x00002000u32) != 0
    }
    #[inline]
    pub const fn with_seq_scaling_matrix_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00004000u32) | ((v as u32) << 14))
    }
    #[inline]
    pub const fn seq_scaling_matrix_present_flag(self) -> bool {
        (self.0 & 0x00004000u32) != 0
    }
    #[inline]
    pub const fn with_vui_parameters_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00008000u32) | ((v as u32) << 15))
    }
    #[inline]
    pub const fn vui_parameters_present_flag(self) -> bool {
        (self.0 & 0x00008000u32) != 0
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoH264SpsFlags>() == 4);
    assert!(::core::mem::align_of::<StdVideoH264SpsFlags>() == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoH264ScalingLists {
    pub scaling_list_present_mask: u16,
    pub use_default_scaling_matrix_mask: u16,
    pub ScalingList4x4:
        [[u8; STD_VIDEO_H264_SCALING_LIST_4X4_NUM_ELEMENTS]; STD_VIDEO_H264_SCALING_LIST_4X4_NUM_LISTS],
    pub ScalingList8x8:
        [[u8; STD_VIDEO_H264_SCALING_LIST_8X8_NUM_ELEMENTS]; STD_VIDEO_H264_SCALING_LIST_8X8_NUM_LISTS],
}
impl Default for StdVideoH264ScalingLists {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoH264ScalingLists>() == 484);
    assert!(::core::mem::align_of::<StdVideoH264ScalingLists>() == 2);
    assert!(::core::mem::offset_of!(StdVideoH264ScalingLists, scaling_list_present_mask) == 0);
    assert!(::core::mem::offset_of!(StdVideoH264ScalingLists, use_default_scaling_matrix_mask) == 2);
    assert!(::core::mem::offset_of!(StdVideoH264ScalingLists, ScalingList4x4) == 4);
    assert!(::core::mem::offset_of!(StdVideoH264ScalingLists, ScalingList8x8) == 100);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoH264SequenceParameterSet {
    pub flags: StdVideoH264SpsFlags,
    pub profile_idc: StdVideoH264ProfileIdc,
    pub level_idc: StdVideoH264LevelIdc,
    pub chroma_format_idc: StdVideoH264ChromaFormatIdc,
    pub seq_parameter_set_id: u8,
    pub bit_depth_luma_minus8: u8,
    pub bit_depth_chroma_minus8: u8,
    pub log2_max_frame_num_minus4: u8,
    pub pic_order_cnt_type: StdVideoH264PocType,
    pub offset_for_non_ref_pic: i32,
    pub offset_for_top_to_bottom_field: i32,
    pub log2_max_pic_order_cnt_lsb_minus4: u8,
    pub num_ref_frames_in_pic_order_cnt_cycle: u8,
    pub max_num_ref_frames: u8,
    pub reserved1: u8,
    pub pic_width_in_mbs_minus1: u32,
    pub pic_height_in_map_units_minus1: u32,
    pub frame_crop_left_offset: u32,
    pub frame_crop_right_offset: u32,
    pub frame_crop_top_offset: u32,
    pub frame_crop_bottom_offset: u32,
    pub reserved2: u32,
    pub pOffsetForRefFrame: *const i32,
    pub pScalingLists: *const StdVideoH264ScalingLists,
    pub pSequenceParameterSetVui: *const StdVideoH264SequenceParameterSetVui,
}
impl Default for StdVideoH264SequenceParameterSet {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoH264SequenceParameterSet>() == 88);
    assert!(::core::mem::align_of::<StdVideoH264SequenceParameterSet>() == 8);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSet, flags) == 0);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSet, profile_idc) == 4);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSet, level_idc) == 8);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSet, chroma_format_idc) == 12);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSet, seq_parameter_set_id) == 16);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSet, bit_depth_luma_minus8) == 17);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSet, bit_depth_chroma_minus8) == 18);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSet, log2_max_frame_num_minus4) == 19);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSet, pic_order_cnt_type) == 20);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSet, offset_for_non_ref_pic) == 24);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSet, offset_for_top_to_bottom_field) == 28);
    assert!(
        ::core::mem::offset_of!(StdVideoH264SequenceParameterSet, log2_max_pic_order_cnt_lsb_minus4) == 32
    );
    assert!(
        ::core::mem::offset_of!(StdVideoH264SequenceParameterSet, num_ref_frames_in_pic_order_cnt_cycle)
            == 33
    );
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSet, max_num_ref_frames) == 34);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSet, reserved1) == 35);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSet, pic_width_in_mbs_minus1) == 36);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSet, pic_height_in_map_units_minus1) == 40);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSet, frame_crop_left_offset) == 44);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSet, frame_crop_right_offset) == 48);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSet, frame_crop_top_offset) == 52);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSet, frame_crop_bottom_offset) == 56);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSet, reserved2) == 60);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSet, pOffsetForRefFrame) == 64);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSet, pScalingLists) == 72);
    assert!(::core::mem::offset_of!(StdVideoH264SequenceParameterSet, pSequenceParameterSetVui) == 80);
};

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdVideoH264PpsFlags(pub u32);
impl StdVideoH264PpsFlags {
    #[inline]
    pub const fn with_transform_8x8_mode_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000001u32) | (v as u32))
    }
    #[inline]
    pub const fn transform_8x8_mode_flag(self) -> bool {
        (self.0 & 0x00000001u32) != 0
    }
    #[inline]
    pub const fn with_redundant_pic_cnt_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000002u32) | ((v as u32) << 1))
    }
    #[inline]
    pub const fn redundant_pic_cnt_present_flag(self) -> bool {
        (self.0 & 0x00000002u32) != 0
    }
    #[inline]
    pub const fn with_constrained_intra_pred_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000004u32) | ((v as u32) << 2))
    }
    #[inline]
    pub const fn constrained_intra_pred_flag(self) -> bool {
        (self.0 & 0x00000004u32) != 0
    }
    #[inline]
    pub const fn with_deblocking_filter_control_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000008u32) | ((v as u32) << 3))
    }
    #[inline]
    pub const fn deblocking_filter_control_present_flag(self) -> bool {
        (self.0 & 0x00000008u32) != 0
    }
    #[inline]
    pub const fn with_weighted_pred_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000010u32) | ((v as u32) << 4))
    }
    #[inline]
    pub const fn weighted_pred_flag(self) -> bool {
        (self.0 & 0x00000010u32) != 0
    }
    #[inline]
    pub const fn with_bottom_field_pic_order_in_frame_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000020u32) | ((v as u32) << 5))
    }
    #[inline]
    pub const fn bottom_field_pic_order_in_frame_present_flag(self) -> bool {
        (self.0 & 0x00000020u32) != 0
    }
    #[inline]
    pub const fn with_entropy_coding_mode_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000040u32) | ((v as u32) << 6))
    }
    #[inline]
    pub const fn entropy_coding_mode_flag(self) -> bool {
        (self.0 & 0x00000040u32) != 0
    }
    #[inline]
    pub const fn with_pic_scaling_matrix_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000080u32) | ((v as u32) << 7))
    }
    #[inline]
    pub const fn pic_scaling_matrix_present_flag(self) -> bool {
        (self.0 & 0x00000080u32) != 0
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoH264PpsFlags>() == 4);
    assert!(::core::mem::align_of::<StdVideoH264PpsFlags>() == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoH264PictureParameterSet {
    pub flags: StdVideoH264PpsFlags,
    pub seq_parameter_set_id: u8,
    pub pic_parameter_set_id: u8,
    pub num_ref_idx_l0_default_active_minus1: u8,
    pub num_ref_idx_l1_default_active_minus1: u8,
    pub weighted_bipred_idc: StdVideoH264WeightedBipredIdc,
    pub pic_init_qp_minus26: i8,
    pub pic_init_qs_minus26: i8,
    pub chroma_qp_index_offset: i8,
    pub second_chroma_qp_index_offset: i8,
    pub pScalingLists: *const StdVideoH264ScalingLists,
}
impl Default for StdVideoH264PictureParameterSet {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoH264PictureParameterSet>() == 24);
    assert!(::core::mem::align_of::<StdVideoH264PictureParameterSet>() == 8);
    assert!(::core::mem::offset_of!(StdVideoH264PictureParameterSet, flags) == 0);
    assert!(::core::mem::offset_of!(StdVideoH264PictureParameterSet, seq_parameter_set_id) == 4);
    assert!(::core::mem::offset_of!(StdVideoH264PictureParameterSet, pic_parameter_set_id) == 5);
    assert!(
        ::core::mem::offset_of!(StdVideoH264PictureParameterSet, num_ref_idx_l0_default_active_minus1) == 6
    );
    assert!(
        ::core::mem::offset_of!(StdVideoH264PictureParameterSet, num_ref_idx_l1_default_active_minus1) == 7
    );
    assert!(::core::mem::offset_of!(StdVideoH264PictureParameterSet, weighted_bipred_idc) == 8);
    assert!(::core::mem::offset_of!(StdVideoH264PictureParameterSet, pic_init_qp_minus26) == 12);
    assert!(::core::mem::offset_of!(StdVideoH264PictureParameterSet, pic_init_qs_minus26) == 13);
    assert!(::core::mem::offset_of!(StdVideoH264PictureParameterSet, chroma_qp_index_offset) == 14);
    assert!(::core::mem::offset_of!(StdVideoH264PictureParameterSet, second_chroma_qp_index_offset) == 15);
    assert!(::core::mem::offset_of!(StdVideoH264PictureParameterSet, pScalingLists) == 16);
};

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdVideoDecodeH264PictureInfoFlags(pub u32);
impl StdVideoDecodeH264PictureInfoFlags {
    #[inline]
    pub const fn with_field_pic_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000001u32) | (v as u32))
    }
    #[inline]
    pub const fn field_pic_flag(self) -> bool {
        (self.0 & 0x00000001u32) != 0
    }
    #[inline]
    pub const fn with_is_intra(self, v: bool) -> Self {
        Self((self.0 & !0x00000002u32) | ((v as u32) << 1))
    }
    #[inline]
    pub const fn is_intra(self) -> bool {
        (self.0 & 0x00000002u32) != 0
    }
    #[inline]
    pub const fn with_IdrPicFlag(self, v: bool) -> Self {
        Self((self.0 & !0x00000004u32) | ((v as u32) << 2))
    }
    #[inline]
    pub const fn IdrPicFlag(self) -> bool {
        (self.0 & 0x00000004u32) != 0
    }
    #[inline]
    pub const fn with_bottom_field_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000008u32) | ((v as u32) << 3))
    }
    #[inline]
    pub const fn bottom_field_flag(self) -> bool {
        (self.0 & 0x00000008u32) != 0
    }
    #[inline]
    pub const fn with_is_reference(self, v: bool) -> Self {
        Self((self.0 & !0x00000010u32) | ((v as u32) << 4))
    }
    #[inline]
    pub const fn is_reference(self) -> bool {
        (self.0 & 0x00000010u32) != 0
    }
    #[inline]
    pub const fn with_complementary_field_pair(self, v: bool) -> Self {
        Self((self.0 & !0x00000020u32) | ((v as u32) << 5))
    }
    #[inline]
    pub const fn complementary_field_pair(self) -> bool {
        (self.0 & 0x00000020u32) != 0
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoDecodeH264PictureInfoFlags>() == 4);
    assert!(::core::mem::align_of::<StdVideoDecodeH264PictureInfoFlags>() == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoDecodeH264PictureInfo {
    pub flags: StdVideoDecodeH264PictureInfoFlags,
    pub seq_parameter_set_id: u8,
    pub pic_parameter_set_id: u8,
    pub reserved1: u8,
    pub reserved2: u8,
    pub frame_num: u16,
    pub idr_pic_id: u16,
    pub PicOrderCnt: [i32; STD_VIDEO_DECODE_H264_FIELD_ORDER_COUNT_LIST_SIZE],
}
impl Default for StdVideoDecodeH264PictureInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoDecodeH264PictureInfo>() == 20);
    assert!(::core::mem::align_of::<StdVideoDecodeH264PictureInfo>() == 4);
    assert!(::core::mem::offset_of!(StdVideoDecodeH264PictureInfo, flags) == 0);
    assert!(::core::mem::offset_of!(StdVideoDecodeH264PictureInfo, seq_parameter_set_id) == 4);
    assert!(::core::mem::offset_of!(StdVideoDecodeH264PictureInfo, pic_parameter_set_id) == 5);
    assert!(::core::mem::offset_of!(StdVideoDecodeH264PictureInfo, reserved1) == 6);
    assert!(::core::mem::offset_of!(StdVideoDecodeH264PictureInfo, reserved2) == 7);
    assert!(::core::mem::offset_of!(StdVideoDecodeH264PictureInfo, frame_num) == 8);
    assert!(::core::mem::offset_of!(StdVideoDecodeH264PictureInfo, idr_pic_id) == 10);
    assert!(::core::mem::offset_of!(StdVideoDecodeH264PictureInfo, PicOrderCnt) == 12);
};

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdVideoDecodeH264ReferenceInfoFlags(pub u32);
impl StdVideoDecodeH264ReferenceInfoFlags {
    #[inline]
    pub const fn with_top_field_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000001u32) | (v as u32))
    }
    #[inline]
    pub const fn top_field_flag(self) -> bool {
        (self.0 & 0x00000001u32) != 0
    }
    #[inline]
    pub const fn with_bottom_field_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000002u32) | ((v as u32) << 1))
    }
    #[inline]
    pub const fn bottom_field_flag(self) -> bool {
        (self.0 & 0x00000002u32) != 0
    }
    #[inline]
    pub const fn with_used_for_long_term_reference(self, v: bool) -> Self {
        Self((self.0 & !0x00000004u32) | ((v as u32) << 2))
    }
    #[inline]
    pub const fn used_for_long_term_reference(self) -> bool {
        (self.0 & 0x00000004u32) != 0
    }
    #[inline]
    pub const fn with_is_non_existing(self, v: bool) -> Self {
        Self((self.0 & !0x00000008u32) | ((v as u32) << 3))
    }
    #[inline]
    pub const fn is_non_existing(self) -> bool {
        (self.0 & 0x00000008u32) != 0
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoDecodeH264ReferenceInfoFlags>() == 4);
    assert!(::core::mem::align_of::<StdVideoDecodeH264ReferenceInfoFlags>() == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoDecodeH264ReferenceInfo {
    pub flags: StdVideoDecodeH264ReferenceInfoFlags,
    pub FrameNum: u16,
    pub reserved: u16,
    pub PicOrderCnt: [i32; STD_VIDEO_DECODE_H264_FIELD_ORDER_COUNT_LIST_SIZE],
}
impl Default for StdVideoDecodeH264ReferenceInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoDecodeH264ReferenceInfo>() == 16);
    assert!(::core::mem::align_of::<StdVideoDecodeH264ReferenceInfo>() == 4);
    assert!(::core::mem::offset_of!(StdVideoDecodeH264ReferenceInfo, flags) == 0);
    assert!(::core::mem::offset_of!(StdVideoDecodeH264ReferenceInfo, FrameNum) == 4);
    assert!(::core::mem::offset_of!(StdVideoDecodeH264ReferenceInfo, reserved) == 6);
    assert!(::core::mem::offset_of!(StdVideoDecodeH264ReferenceInfo, PicOrderCnt) == 8);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoH265DecPicBufMgr {
    pub max_latency_increase_plus1: [u32; STD_VIDEO_H265_SUBLAYERS_LIST_SIZE],
    pub max_dec_pic_buffering_minus1: [u8; STD_VIDEO_H265_SUBLAYERS_LIST_SIZE],
    pub max_num_reorder_pics: [u8; STD_VIDEO_H265_SUBLAYERS_LIST_SIZE],
}
impl Default for StdVideoH265DecPicBufMgr {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoH265DecPicBufMgr>() == 44);
    assert!(::core::mem::align_of::<StdVideoH265DecPicBufMgr>() == 4);
    assert!(::core::mem::offset_of!(StdVideoH265DecPicBufMgr, max_latency_increase_plus1) == 0);
    assert!(::core::mem::offset_of!(StdVideoH265DecPicBufMgr, max_dec_pic_buffering_minus1) == 28);
    assert!(::core::mem::offset_of!(StdVideoH265DecPicBufMgr, max_num_reorder_pics) == 35);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoH265SubLayerHrdParameters {
    pub bit_rate_value_minus1: [u32; STD_VIDEO_H265_CPB_CNT_LIST_SIZE],
    pub cpb_size_value_minus1: [u32; STD_VIDEO_H265_CPB_CNT_LIST_SIZE],
    pub cpb_size_du_value_minus1: [u32; STD_VIDEO_H265_CPB_CNT_LIST_SIZE],
    pub bit_rate_du_value_minus1: [u32; STD_VIDEO_H265_CPB_CNT_LIST_SIZE],
    pub cbr_flag: u32,
}
impl Default for StdVideoH265SubLayerHrdParameters {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoH265SubLayerHrdParameters>() == 516);
    assert!(::core::mem::align_of::<StdVideoH265SubLayerHrdParameters>() == 4);
    assert!(::core::mem::offset_of!(StdVideoH265SubLayerHrdParameters, bit_rate_value_minus1) == 0);
    assert!(::core::mem::offset_of!(StdVideoH265SubLayerHrdParameters, cpb_size_value_minus1) == 128);
    assert!(::core::mem::offset_of!(StdVideoH265SubLayerHrdParameters, cpb_size_du_value_minus1) == 256);
    assert!(::core::mem::offset_of!(StdVideoH265SubLayerHrdParameters, bit_rate_du_value_minus1) == 384);
    assert!(::core::mem::offset_of!(StdVideoH265SubLayerHrdParameters, cbr_flag) == 512);
};

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdVideoH265HrdFlags(pub u32);
impl StdVideoH265HrdFlags {
    #[inline]
    pub const fn with_nal_hrd_parameters_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000001u32) | (v as u32))
    }
    #[inline]
    pub const fn nal_hrd_parameters_present_flag(self) -> bool {
        (self.0 & 0x00000001u32) != 0
    }
    #[inline]
    pub const fn with_vcl_hrd_parameters_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000002u32) | ((v as u32) << 1))
    }
    #[inline]
    pub const fn vcl_hrd_parameters_present_flag(self) -> bool {
        (self.0 & 0x00000002u32) != 0
    }
    #[inline]
    pub const fn with_sub_pic_hrd_params_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000004u32) | ((v as u32) << 2))
    }
    #[inline]
    pub const fn sub_pic_hrd_params_present_flag(self) -> bool {
        (self.0 & 0x00000004u32) != 0
    }
    #[inline]
    pub const fn with_sub_pic_cpb_params_in_pic_timing_sei_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000008u32) | ((v as u32) << 3))
    }
    #[inline]
    pub const fn sub_pic_cpb_params_in_pic_timing_sei_flag(self) -> bool {
        (self.0 & 0x00000008u32) != 0
    }
    #[inline]
    pub const fn with_fixed_pic_rate_general_flag(self, v: u8) -> Self {
        Self((self.0 & !0x00000ff0u32) | (((v as u32) & 0xffu32) << 4))
    }
    #[inline]
    pub const fn fixed_pic_rate_general_flag(self) -> u8 {
        ((self.0 >> 4) & 0xffu32) as u8
    }
    #[inline]
    pub const fn with_fixed_pic_rate_within_cvs_flag(self, v: u8) -> Self {
        Self((self.0 & !0x000ff000u32) | (((v as u32) & 0xffu32) << 12))
    }
    #[inline]
    pub const fn fixed_pic_rate_within_cvs_flag(self) -> u8 {
        ((self.0 >> 12) & 0xffu32) as u8
    }
    #[inline]
    pub const fn with_low_delay_hrd_flag(self, v: u8) -> Self {
        Self((self.0 & !0x0ff00000u32) | (((v as u32) & 0xffu32) << 20))
    }
    #[inline]
    pub const fn low_delay_hrd_flag(self) -> u8 {
        ((self.0 >> 20) & 0xffu32) as u8
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoH265HrdFlags>() == 4);
    assert!(::core::mem::align_of::<StdVideoH265HrdFlags>() == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoH265HrdParameters {
    pub flags: StdVideoH265HrdFlags,
    pub tick_divisor_minus2: u8,
    pub du_cpb_removal_delay_increment_length_minus1: u8,
    pub dpb_output_delay_du_length_minus1: u8,
    pub bit_rate_scale: u8,
    pub cpb_size_scale: u8,
    pub cpb_size_du_scale: u8,
    pub initial_cpb_removal_delay_length_minus1: u8,
    pub au_cpb_removal_delay_length_minus1: u8,
    pub dpb_output_delay_length_minus1: u8,
    pub cpb_cnt_minus1: [u8; STD_VIDEO_H265_SUBLAYERS_LIST_SIZE],
    pub elemental_duration_in_tc_minus1: [u16; STD_VIDEO_H265_SUBLAYERS_LIST_SIZE],
    pub reserved: [u16; 3],
    pub pSubLayerHrdParametersNal: *const StdVideoH265SubLayerHrdParameters,
    pub pSubLayerHrdParametersVcl: *const StdVideoH265SubLayerHrdParameters,
}
impl Default for StdVideoH265HrdParameters {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoH265HrdParameters>() == 56);
    assert!(::core::mem::align_of::<StdVideoH265HrdParameters>() == 8);
    assert!(::core::mem::offset_of!(StdVideoH265HrdParameters, flags) == 0);
    assert!(::core::mem::offset_of!(StdVideoH265HrdParameters, tick_divisor_minus2) == 4);
    assert!(
        ::core::mem::offset_of!(StdVideoH265HrdParameters, du_cpb_removal_delay_increment_length_minus1) == 5
    );
    assert!(::core::mem::offset_of!(StdVideoH265HrdParameters, dpb_output_delay_du_length_minus1) == 6);
    assert!(::core::mem::offset_of!(StdVideoH265HrdParameters, bit_rate_scale) == 7);
    assert!(::core::mem::offset_of!(StdVideoH265HrdParameters, cpb_size_scale) == 8);
    assert!(::core::mem::offset_of!(StdVideoH265HrdParameters, cpb_size_du_scale) == 9);
    assert!(
        ::core::mem::offset_of!(StdVideoH265HrdParameters, initial_cpb_removal_delay_length_minus1) == 10
    );
    assert!(::core::mem::offset_of!(StdVideoH265HrdParameters, au_cpb_removal_delay_length_minus1) == 11);
    assert!(::core::mem::offset_of!(StdVideoH265HrdParameters, dpb_output_delay_length_minus1) == 12);
    assert!(::core::mem::offset_of!(StdVideoH265HrdParameters, cpb_cnt_minus1) == 13);
    assert!(::core::mem::offset_of!(StdVideoH265HrdParameters, elemental_duration_in_tc_minus1) == 20);
    assert!(::core::mem::offset_of!(StdVideoH265HrdParameters, reserved) == 34);
    assert!(::core::mem::offset_of!(StdVideoH265HrdParameters, pSubLayerHrdParametersNal) == 40);
    assert!(::core::mem::offset_of!(StdVideoH265HrdParameters, pSubLayerHrdParametersVcl) == 48);
};

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdVideoH265VpsFlags(pub u32);
impl StdVideoH265VpsFlags {
    #[inline]
    pub const fn with_vps_temporal_id_nesting_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000001u32) | (v as u32))
    }
    #[inline]
    pub const fn vps_temporal_id_nesting_flag(self) -> bool {
        (self.0 & 0x00000001u32) != 0
    }
    #[inline]
    pub const fn with_vps_sub_layer_ordering_info_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000002u32) | ((v as u32) << 1))
    }
    #[inline]
    pub const fn vps_sub_layer_ordering_info_present_flag(self) -> bool {
        (self.0 & 0x00000002u32) != 0
    }
    #[inline]
    pub const fn with_vps_timing_info_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000004u32) | ((v as u32) << 2))
    }
    #[inline]
    pub const fn vps_timing_info_present_flag(self) -> bool {
        (self.0 & 0x00000004u32) != 0
    }
    #[inline]
    pub const fn with_vps_poc_proportional_to_timing_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000008u32) | ((v as u32) << 3))
    }
    #[inline]
    pub const fn vps_poc_proportional_to_timing_flag(self) -> bool {
        (self.0 & 0x00000008u32) != 0
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoH265VpsFlags>() == 4);
    assert!(::core::mem::align_of::<StdVideoH265VpsFlags>() == 4);
};

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdVideoH265ProfileTierLevelFlags(pub u32);
impl StdVideoH265ProfileTierLevelFlags {
    #[inline]
    pub const fn with_general_tier_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000001u32) | (v as u32))
    }
    #[inline]
    pub const fn general_tier_flag(self) -> bool {
        (self.0 & 0x00000001u32) != 0
    }
    #[inline]
    pub const fn with_general_progressive_source_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000002u32) | ((v as u32) << 1))
    }
    #[inline]
    pub const fn general_progressive_source_flag(self) -> bool {
        (self.0 & 0x00000002u32) != 0
    }
    #[inline]
    pub const fn with_general_interlaced_source_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000004u32) | ((v as u32) << 2))
    }
    #[inline]
    pub const fn general_interlaced_source_flag(self) -> bool {
        (self.0 & 0x00000004u32) != 0
    }
    #[inline]
    pub const fn with_general_non_packed_constraint_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000008u32) | ((v as u32) << 3))
    }
    #[inline]
    pub const fn general_non_packed_constraint_flag(self) -> bool {
        (self.0 & 0x00000008u32) != 0
    }
    #[inline]
    pub const fn with_general_frame_only_constraint_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000010u32) | ((v as u32) << 4))
    }
    #[inline]
    pub const fn general_frame_only_constraint_flag(self) -> bool {
        (self.0 & 0x00000010u32) != 0
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoH265ProfileTierLevelFlags>() == 4);
    assert!(::core::mem::align_of::<StdVideoH265ProfileTierLevelFlags>() == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoH265ProfileTierLevel {
    pub flags: StdVideoH265ProfileTierLevelFlags,
    pub general_profile_idc: StdVideoH265ProfileIdc,
    pub general_level_idc: StdVideoH265LevelIdc,
}
impl Default for StdVideoH265ProfileTierLevel {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoH265ProfileTierLevel>() == 12);
    assert!(::core::mem::align_of::<StdVideoH265ProfileTierLevel>() == 4);
    assert!(::core::mem::offset_of!(StdVideoH265ProfileTierLevel, flags) == 0);
    assert!(::core::mem::offset_of!(StdVideoH265ProfileTierLevel, general_profile_idc) == 4);
    assert!(::core::mem::offset_of!(StdVideoH265ProfileTierLevel, general_level_idc) == 8);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoH265VideoParameterSet {
    pub flags: StdVideoH265VpsFlags,
    pub vps_video_parameter_set_id: u8,
    pub vps_max_sub_layers_minus1: u8,
    pub reserved1: u8,
    pub reserved2: u8,
    pub vps_num_units_in_tick: u32,
    pub vps_time_scale: u32,
    pub vps_num_ticks_poc_diff_one_minus1: u32,
    pub reserved3: u32,
    pub pDecPicBufMgr: *const StdVideoH265DecPicBufMgr,
    pub pHrdParameters: *const StdVideoH265HrdParameters,
    pub pProfileTierLevel: *const StdVideoH265ProfileTierLevel,
}
impl Default for StdVideoH265VideoParameterSet {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoH265VideoParameterSet>() == 48);
    assert!(::core::mem::align_of::<StdVideoH265VideoParameterSet>() == 8);
    assert!(::core::mem::offset_of!(StdVideoH265VideoParameterSet, flags) == 0);
    assert!(::core::mem::offset_of!(StdVideoH265VideoParameterSet, vps_video_parameter_set_id) == 4);
    assert!(::core::mem::offset_of!(StdVideoH265VideoParameterSet, vps_max_sub_layers_minus1) == 5);
    assert!(::core::mem::offset_of!(StdVideoH265VideoParameterSet, reserved1) == 6);
    assert!(::core::mem::offset_of!(StdVideoH265VideoParameterSet, reserved2) == 7);
    assert!(::core::mem::offset_of!(StdVideoH265VideoParameterSet, vps_num_units_in_tick) == 8);
    assert!(::core::mem::offset_of!(StdVideoH265VideoParameterSet, vps_time_scale) == 12);
    assert!(::core::mem::offset_of!(StdVideoH265VideoParameterSet, vps_num_ticks_poc_diff_one_minus1) == 16);
    assert!(::core::mem::offset_of!(StdVideoH265VideoParameterSet, reserved3) == 20);
    assert!(::core::mem::offset_of!(StdVideoH265VideoParameterSet, pDecPicBufMgr) == 24);
    assert!(::core::mem::offset_of!(StdVideoH265VideoParameterSet, pHrdParameters) == 32);
    assert!(::core::mem::offset_of!(StdVideoH265VideoParameterSet, pProfileTierLevel) == 40);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoH265ScalingLists {
    pub ScalingList4x4:
        [[u8; STD_VIDEO_H265_SCALING_LIST_4X4_NUM_ELEMENTS]; STD_VIDEO_H265_SCALING_LIST_4X4_NUM_LISTS],
    pub ScalingList8x8:
        [[u8; STD_VIDEO_H265_SCALING_LIST_8X8_NUM_ELEMENTS]; STD_VIDEO_H265_SCALING_LIST_8X8_NUM_LISTS],
    pub ScalingList16x16:
        [[u8; STD_VIDEO_H265_SCALING_LIST_16X16_NUM_ELEMENTS]; STD_VIDEO_H265_SCALING_LIST_16X16_NUM_LISTS],
    pub ScalingList32x32:
        [[u8; STD_VIDEO_H265_SCALING_LIST_32X32_NUM_ELEMENTS]; STD_VIDEO_H265_SCALING_LIST_32X32_NUM_LISTS],
    pub ScalingListDCCoef16x16: [u8; STD_VIDEO_H265_SCALING_LIST_16X16_NUM_LISTS],
    pub ScalingListDCCoef32x32: [u8; STD_VIDEO_H265_SCALING_LIST_32X32_NUM_LISTS],
}
impl Default for StdVideoH265ScalingLists {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoH265ScalingLists>() == 1000);
    assert!(::core::mem::align_of::<StdVideoH265ScalingLists>() == 1);
    assert!(::core::mem::offset_of!(StdVideoH265ScalingLists, ScalingList4x4) == 0);
    assert!(::core::mem::offset_of!(StdVideoH265ScalingLists, ScalingList8x8) == 96);
    assert!(::core::mem::offset_of!(StdVideoH265ScalingLists, ScalingList16x16) == 480);
    assert!(::core::mem::offset_of!(StdVideoH265ScalingLists, ScalingList32x32) == 864);
    assert!(::core::mem::offset_of!(StdVideoH265ScalingLists, ScalingListDCCoef16x16) == 992);
    assert!(::core::mem::offset_of!(StdVideoH265ScalingLists, ScalingListDCCoef32x32) == 998);
};

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdVideoH265SpsVuiFlags(pub u32);
impl StdVideoH265SpsVuiFlags {
    #[inline]
    pub const fn with_aspect_ratio_info_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000001u32) | (v as u32))
    }
    #[inline]
    pub const fn aspect_ratio_info_present_flag(self) -> bool {
        (self.0 & 0x00000001u32) != 0
    }
    #[inline]
    pub const fn with_overscan_info_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000002u32) | ((v as u32) << 1))
    }
    #[inline]
    pub const fn overscan_info_present_flag(self) -> bool {
        (self.0 & 0x00000002u32) != 0
    }
    #[inline]
    pub const fn with_overscan_appropriate_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000004u32) | ((v as u32) << 2))
    }
    #[inline]
    pub const fn overscan_appropriate_flag(self) -> bool {
        (self.0 & 0x00000004u32) != 0
    }
    #[inline]
    pub const fn with_video_signal_type_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000008u32) | ((v as u32) << 3))
    }
    #[inline]
    pub const fn video_signal_type_present_flag(self) -> bool {
        (self.0 & 0x00000008u32) != 0
    }
    #[inline]
    pub const fn with_video_full_range_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000010u32) | ((v as u32) << 4))
    }
    #[inline]
    pub const fn video_full_range_flag(self) -> bool {
        (self.0 & 0x00000010u32) != 0
    }
    #[inline]
    pub const fn with_colour_description_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000020u32) | ((v as u32) << 5))
    }
    #[inline]
    pub const fn colour_description_present_flag(self) -> bool {
        (self.0 & 0x00000020u32) != 0
    }
    #[inline]
    pub const fn with_chroma_loc_info_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000040u32) | ((v as u32) << 6))
    }
    #[inline]
    pub const fn chroma_loc_info_present_flag(self) -> bool {
        (self.0 & 0x00000040u32) != 0
    }
    #[inline]
    pub const fn with_neutral_chroma_indication_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000080u32) | ((v as u32) << 7))
    }
    #[inline]
    pub const fn neutral_chroma_indication_flag(self) -> bool {
        (self.0 & 0x00000080u32) != 0
    }
    #[inline]
    pub const fn with_field_seq_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000100u32) | ((v as u32) << 8))
    }
    #[inline]
    pub const fn field_seq_flag(self) -> bool {
        (self.0 & 0x00000100u32) != 0
    }
    #[inline]
    pub const fn with_frame_field_info_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000200u32) | ((v as u32) << 9))
    }
    #[inline]
    pub const fn frame_field_info_present_flag(self) -> bool {
        (self.0 & 0x00000200u32) != 0
    }
    #[inline]
    pub const fn with_default_display_window_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000400u32) | ((v as u32) << 10))
    }
    #[inline]
    pub const fn default_display_window_flag(self) -> bool {
        (self.0 & 0x00000400u32) != 0
    }
    #[inline]
    pub const fn with_vui_timing_info_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000800u32) | ((v as u32) << 11))
    }
    #[inline]
    pub const fn vui_timing_info_present_flag(self) -> bool {
        (self.0 & 0x00000800u32) != 0
    }
    #[inline]
    pub const fn with_vui_poc_proportional_to_timing_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00001000u32) | ((v as u32) << 12))
    }
    #[inline]
    pub const fn vui_poc_proportional_to_timing_flag(self) -> bool {
        (self.0 & 0x00001000u32) != 0
    }
    #[inline]
    pub const fn with_vui_hrd_parameters_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00002000u32) | ((v as u32) << 13))
    }
    #[inline]
    pub const fn vui_hrd_parameters_present_flag(self) -> bool {
        (self.0 & 0x00002000u32) != 0
    }
    #[inline]
    pub const fn with_bitstream_restriction_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00004000u32) | ((v as u32) << 14))
    }
    #[inline]
    pub const fn bitstream_restriction_flag(self) -> bool {
        (self.0 & 0x00004000u32) != 0
    }
    #[inline]
    pub const fn with_tiles_fixed_structure_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00008000u32) | ((v as u32) << 15))
    }
    #[inline]
    pub const fn tiles_fixed_structure_flag(self) -> bool {
        (self.0 & 0x00008000u32) != 0
    }
    #[inline]
    pub const fn with_motion_vectors_over_pic_boundaries_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00010000u32) | ((v as u32) << 16))
    }
    #[inline]
    pub const fn motion_vectors_over_pic_boundaries_flag(self) -> bool {
        (self.0 & 0x00010000u32) != 0
    }
    #[inline]
    pub const fn with_restricted_ref_pic_lists_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00020000u32) | ((v as u32) << 17))
    }
    #[inline]
    pub const fn restricted_ref_pic_lists_flag(self) -> bool {
        (self.0 & 0x00020000u32) != 0
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoH265SpsVuiFlags>() == 4);
    assert!(::core::mem::align_of::<StdVideoH265SpsVuiFlags>() == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoH265SequenceParameterSetVui {
    pub flags: StdVideoH265SpsVuiFlags,
    pub aspect_ratio_idc: StdVideoH265AspectRatioIdc,
    pub sar_width: u16,
    pub sar_height: u16,
    pub video_format: u8,
    pub colour_primaries: u8,
    pub transfer_characteristics: u8,
    pub matrix_coeffs: u8,
    pub chroma_sample_loc_type_top_field: u8,
    pub chroma_sample_loc_type_bottom_field: u8,
    pub reserved1: u8,
    pub reserved2: u8,
    pub def_disp_win_left_offset: u16,
    pub def_disp_win_right_offset: u16,
    pub def_disp_win_top_offset: u16,
    pub def_disp_win_bottom_offset: u16,
    pub vui_num_units_in_tick: u32,
    pub vui_time_scale: u32,
    pub vui_num_ticks_poc_diff_one_minus1: u32,
    pub min_spatial_segmentation_idc: u16,
    pub reserved3: u16,
    pub max_bytes_per_pic_denom: u8,
    pub max_bits_per_min_cu_denom: u8,
    pub log2_max_mv_length_horizontal: u8,
    pub log2_max_mv_length_vertical: u8,
    pub pHrdParameters: *const StdVideoH265HrdParameters,
}
impl Default for StdVideoH265SequenceParameterSetVui {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoH265SequenceParameterSetVui>() == 56);
    assert!(::core::mem::align_of::<StdVideoH265SequenceParameterSetVui>() == 8);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSetVui, flags) == 0);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSetVui, aspect_ratio_idc) == 4);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSetVui, sar_width) == 8);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSetVui, sar_height) == 10);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSetVui, video_format) == 12);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSetVui, colour_primaries) == 13);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSetVui, transfer_characteristics) == 14);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSetVui, matrix_coeffs) == 15);
    assert!(
        ::core::mem::offset_of!(StdVideoH265SequenceParameterSetVui, chroma_sample_loc_type_top_field) == 16
    );
    assert!(
        ::core::mem::offset_of!(StdVideoH265SequenceParameterSetVui, chroma_sample_loc_type_bottom_field)
            == 17
    );
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSetVui, reserved1) == 18);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSetVui, reserved2) == 19);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSetVui, def_disp_win_left_offset) == 20);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSetVui, def_disp_win_right_offset) == 22);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSetVui, def_disp_win_top_offset) == 24);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSetVui, def_disp_win_bottom_offset) == 26);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSetVui, vui_num_units_in_tick) == 28);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSetVui, vui_time_scale) == 32);
    assert!(
        ::core::mem::offset_of!(StdVideoH265SequenceParameterSetVui, vui_num_ticks_poc_diff_one_minus1) == 36
    );
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSetVui, min_spatial_segmentation_idc) == 40);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSetVui, reserved3) == 42);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSetVui, max_bytes_per_pic_denom) == 44);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSetVui, max_bits_per_min_cu_denom) == 45);
    assert!(
        ::core::mem::offset_of!(StdVideoH265SequenceParameterSetVui, log2_max_mv_length_horizontal) == 46
    );
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSetVui, log2_max_mv_length_vertical) == 47);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSetVui, pHrdParameters) == 48);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoH265PredictorPaletteEntries {
    pub PredictorPaletteEntries: [[u16; STD_VIDEO_H265_PREDICTOR_PALETTE_COMP_ENTRIES_LIST_SIZE];
        STD_VIDEO_H265_PREDICTOR_PALETTE_COMPONENTS_LIST_SIZE],
}
impl Default for StdVideoH265PredictorPaletteEntries {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoH265PredictorPaletteEntries>() == 768);
    assert!(::core::mem::align_of::<StdVideoH265PredictorPaletteEntries>() == 2);
    assert!(::core::mem::offset_of!(StdVideoH265PredictorPaletteEntries, PredictorPaletteEntries) == 0);
};

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdVideoH265SpsFlags(pub u32);
impl StdVideoH265SpsFlags {
    #[inline]
    pub const fn with_sps_temporal_id_nesting_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000001u32) | (v as u32))
    }
    #[inline]
    pub const fn sps_temporal_id_nesting_flag(self) -> bool {
        (self.0 & 0x00000001u32) != 0
    }
    #[inline]
    pub const fn with_separate_colour_plane_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000002u32) | ((v as u32) << 1))
    }
    #[inline]
    pub const fn separate_colour_plane_flag(self) -> bool {
        (self.0 & 0x00000002u32) != 0
    }
    #[inline]
    pub const fn with_conformance_window_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000004u32) | ((v as u32) << 2))
    }
    #[inline]
    pub const fn conformance_window_flag(self) -> bool {
        (self.0 & 0x00000004u32) != 0
    }
    #[inline]
    pub const fn with_sps_sub_layer_ordering_info_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000008u32) | ((v as u32) << 3))
    }
    #[inline]
    pub const fn sps_sub_layer_ordering_info_present_flag(self) -> bool {
        (self.0 & 0x00000008u32) != 0
    }
    #[inline]
    pub const fn with_scaling_list_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000010u32) | ((v as u32) << 4))
    }
    #[inline]
    pub const fn scaling_list_enabled_flag(self) -> bool {
        (self.0 & 0x00000010u32) != 0
    }
    #[inline]
    pub const fn with_sps_scaling_list_data_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000020u32) | ((v as u32) << 5))
    }
    #[inline]
    pub const fn sps_scaling_list_data_present_flag(self) -> bool {
        (self.0 & 0x00000020u32) != 0
    }
    #[inline]
    pub const fn with_amp_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000040u32) | ((v as u32) << 6))
    }
    #[inline]
    pub const fn amp_enabled_flag(self) -> bool {
        (self.0 & 0x00000040u32) != 0
    }
    #[inline]
    pub const fn with_sample_adaptive_offset_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000080u32) | ((v as u32) << 7))
    }
    #[inline]
    pub const fn sample_adaptive_offset_enabled_flag(self) -> bool {
        (self.0 & 0x00000080u32) != 0
    }
    #[inline]
    pub const fn with_pcm_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000100u32) | ((v as u32) << 8))
    }
    #[inline]
    pub const fn pcm_enabled_flag(self) -> bool {
        (self.0 & 0x00000100u32) != 0
    }
    #[inline]
    pub const fn with_pcm_loop_filter_disabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000200u32) | ((v as u32) << 9))
    }
    #[inline]
    pub const fn pcm_loop_filter_disabled_flag(self) -> bool {
        (self.0 & 0x00000200u32) != 0
    }
    #[inline]
    pub const fn with_long_term_ref_pics_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000400u32) | ((v as u32) << 10))
    }
    #[inline]
    pub const fn long_term_ref_pics_present_flag(self) -> bool {
        (self.0 & 0x00000400u32) != 0
    }
    #[inline]
    pub const fn with_sps_temporal_mvp_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000800u32) | ((v as u32) << 11))
    }
    #[inline]
    pub const fn sps_temporal_mvp_enabled_flag(self) -> bool {
        (self.0 & 0x00000800u32) != 0
    }
    #[inline]
    pub const fn with_strong_intra_smoothing_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00001000u32) | ((v as u32) << 12))
    }
    #[inline]
    pub const fn strong_intra_smoothing_enabled_flag(self) -> bool {
        (self.0 & 0x00001000u32) != 0
    }
    #[inline]
    pub const fn with_vui_parameters_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00002000u32) | ((v as u32) << 13))
    }
    #[inline]
    pub const fn vui_parameters_present_flag(self) -> bool {
        (self.0 & 0x00002000u32) != 0
    }
    #[inline]
    pub const fn with_sps_extension_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00004000u32) | ((v as u32) << 14))
    }
    #[inline]
    pub const fn sps_extension_present_flag(self) -> bool {
        (self.0 & 0x00004000u32) != 0
    }
    #[inline]
    pub const fn with_sps_range_extension_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00008000u32) | ((v as u32) << 15))
    }
    #[inline]
    pub const fn sps_range_extension_flag(self) -> bool {
        (self.0 & 0x00008000u32) != 0
    }
    #[inline]
    pub const fn with_transform_skip_rotation_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00010000u32) | ((v as u32) << 16))
    }
    #[inline]
    pub const fn transform_skip_rotation_enabled_flag(self) -> bool {
        (self.0 & 0x00010000u32) != 0
    }
    #[inline]
    pub const fn with_transform_skip_context_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00020000u32) | ((v as u32) << 17))
    }
    #[inline]
    pub const fn transform_skip_context_enabled_flag(self) -> bool {
        (self.0 & 0x00020000u32) != 0
    }
    #[inline]
    pub const fn with_implicit_rdpcm_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00040000u32) | ((v as u32) << 18))
    }
    #[inline]
    pub const fn implicit_rdpcm_enabled_flag(self) -> bool {
        (self.0 & 0x00040000u32) != 0
    }
    #[inline]
    pub const fn with_explicit_rdpcm_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00080000u32) | ((v as u32) << 19))
    }
    #[inline]
    pub const fn explicit_rdpcm_enabled_flag(self) -> bool {
        (self.0 & 0x00080000u32) != 0
    }
    #[inline]
    pub const fn with_extended_precision_processing_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00100000u32) | ((v as u32) << 20))
    }
    #[inline]
    pub const fn extended_precision_processing_flag(self) -> bool {
        (self.0 & 0x00100000u32) != 0
    }
    #[inline]
    pub const fn with_intra_smoothing_disabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00200000u32) | ((v as u32) << 21))
    }
    #[inline]
    pub const fn intra_smoothing_disabled_flag(self) -> bool {
        (self.0 & 0x00200000u32) != 0
    }
    #[inline]
    pub const fn with_high_precision_offsets_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00400000u32) | ((v as u32) << 22))
    }
    #[inline]
    pub const fn high_precision_offsets_enabled_flag(self) -> bool {
        (self.0 & 0x00400000u32) != 0
    }
    #[inline]
    pub const fn with_persistent_rice_adaptation_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00800000u32) | ((v as u32) << 23))
    }
    #[inline]
    pub const fn persistent_rice_adaptation_enabled_flag(self) -> bool {
        (self.0 & 0x00800000u32) != 0
    }
    #[inline]
    pub const fn with_cabac_bypass_alignment_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x01000000u32) | ((v as u32) << 24))
    }
    #[inline]
    pub const fn cabac_bypass_alignment_enabled_flag(self) -> bool {
        (self.0 & 0x01000000u32) != 0
    }
    #[inline]
    pub const fn with_sps_scc_extension_flag(self, v: bool) -> Self {
        Self((self.0 & !0x02000000u32) | ((v as u32) << 25))
    }
    #[inline]
    pub const fn sps_scc_extension_flag(self) -> bool {
        (self.0 & 0x02000000u32) != 0
    }
    #[inline]
    pub const fn with_sps_curr_pic_ref_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x04000000u32) | ((v as u32) << 26))
    }
    #[inline]
    pub const fn sps_curr_pic_ref_enabled_flag(self) -> bool {
        (self.0 & 0x04000000u32) != 0
    }
    #[inline]
    pub const fn with_palette_mode_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x08000000u32) | ((v as u32) << 27))
    }
    #[inline]
    pub const fn palette_mode_enabled_flag(self) -> bool {
        (self.0 & 0x08000000u32) != 0
    }
    #[inline]
    pub const fn with_sps_palette_predictor_initializers_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x10000000u32) | ((v as u32) << 28))
    }
    #[inline]
    pub const fn sps_palette_predictor_initializers_present_flag(self) -> bool {
        (self.0 & 0x10000000u32) != 0
    }
    #[inline]
    pub const fn with_intra_boundary_filtering_disabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x20000000u32) | ((v as u32) << 29))
    }
    #[inline]
    pub const fn intra_boundary_filtering_disabled_flag(self) -> bool {
        (self.0 & 0x20000000u32) != 0
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoH265SpsFlags>() == 4);
    assert!(::core::mem::align_of::<StdVideoH265SpsFlags>() == 4);
};

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdVideoH265ShortTermRefPicSetFlags(pub u32);
impl StdVideoH265ShortTermRefPicSetFlags {
    #[inline]
    pub const fn with_inter_ref_pic_set_prediction_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000001u32) | (v as u32))
    }
    #[inline]
    pub const fn inter_ref_pic_set_prediction_flag(self) -> bool {
        (self.0 & 0x00000001u32) != 0
    }
    #[inline]
    pub const fn with_delta_rps_sign(self, v: bool) -> Self {
        Self((self.0 & !0x00000002u32) | ((v as u32) << 1))
    }
    #[inline]
    pub const fn delta_rps_sign(self) -> bool {
        (self.0 & 0x00000002u32) != 0
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoH265ShortTermRefPicSetFlags>() == 4);
    assert!(::core::mem::align_of::<StdVideoH265ShortTermRefPicSetFlags>() == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoH265ShortTermRefPicSet {
    pub flags: StdVideoH265ShortTermRefPicSetFlags,
    pub delta_idx_minus1: u32,
    pub use_delta_flag: u16,
    pub abs_delta_rps_minus1: u16,
    pub used_by_curr_pic_flag: u16,
    pub used_by_curr_pic_s0_flag: u16,
    pub used_by_curr_pic_s1_flag: u16,
    pub reserved1: u16,
    pub reserved2: u8,
    pub reserved3: u8,
    pub num_negative_pics: u8,
    pub num_positive_pics: u8,
    pub delta_poc_s0_minus1: [u16; STD_VIDEO_H265_MAX_DPB_SIZE],
    pub delta_poc_s1_minus1: [u16; STD_VIDEO_H265_MAX_DPB_SIZE],
}
impl Default for StdVideoH265ShortTermRefPicSet {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoH265ShortTermRefPicSet>() == 88);
    assert!(::core::mem::align_of::<StdVideoH265ShortTermRefPicSet>() == 4);
    assert!(::core::mem::offset_of!(StdVideoH265ShortTermRefPicSet, flags) == 0);
    assert!(::core::mem::offset_of!(StdVideoH265ShortTermRefPicSet, delta_idx_minus1) == 4);
    assert!(::core::mem::offset_of!(StdVideoH265ShortTermRefPicSet, use_delta_flag) == 8);
    assert!(::core::mem::offset_of!(StdVideoH265ShortTermRefPicSet, abs_delta_rps_minus1) == 10);
    assert!(::core::mem::offset_of!(StdVideoH265ShortTermRefPicSet, used_by_curr_pic_flag) == 12);
    assert!(::core::mem::offset_of!(StdVideoH265ShortTermRefPicSet, used_by_curr_pic_s0_flag) == 14);
    assert!(::core::mem::offset_of!(StdVideoH265ShortTermRefPicSet, used_by_curr_pic_s1_flag) == 16);
    assert!(::core::mem::offset_of!(StdVideoH265ShortTermRefPicSet, reserved1) == 18);
    assert!(::core::mem::offset_of!(StdVideoH265ShortTermRefPicSet, reserved2) == 20);
    assert!(::core::mem::offset_of!(StdVideoH265ShortTermRefPicSet, reserved3) == 21);
    assert!(::core::mem::offset_of!(StdVideoH265ShortTermRefPicSet, num_negative_pics) == 22);
    assert!(::core::mem::offset_of!(StdVideoH265ShortTermRefPicSet, num_positive_pics) == 23);
    assert!(::core::mem::offset_of!(StdVideoH265ShortTermRefPicSet, delta_poc_s0_minus1) == 24);
    assert!(::core::mem::offset_of!(StdVideoH265ShortTermRefPicSet, delta_poc_s1_minus1) == 56);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoH265LongTermRefPicsSps {
    pub used_by_curr_pic_lt_sps_flag: u32,
    pub lt_ref_pic_poc_lsb_sps: [u32; STD_VIDEO_H265_MAX_LONG_TERM_REF_PICS_SPS],
}
impl Default for StdVideoH265LongTermRefPicsSps {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoH265LongTermRefPicsSps>() == 132);
    assert!(::core::mem::align_of::<StdVideoH265LongTermRefPicsSps>() == 4);
    assert!(::core::mem::offset_of!(StdVideoH265LongTermRefPicsSps, used_by_curr_pic_lt_sps_flag) == 0);
    assert!(::core::mem::offset_of!(StdVideoH265LongTermRefPicsSps, lt_ref_pic_poc_lsb_sps) == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoH265SequenceParameterSet {
    pub flags: StdVideoH265SpsFlags,
    pub chroma_format_idc: StdVideoH265ChromaFormatIdc,
    pub pic_width_in_luma_samples: u32,
    pub pic_height_in_luma_samples: u32,
    pub sps_video_parameter_set_id: u8,
    pub sps_max_sub_layers_minus1: u8,
    pub sps_seq_parameter_set_id: u8,
    pub bit_depth_luma_minus8: u8,
    pub bit_depth_chroma_minus8: u8,
    pub log2_max_pic_order_cnt_lsb_minus4: u8,
    pub log2_min_luma_coding_block_size_minus3: u8,
    pub log2_diff_max_min_luma_coding_block_size: u8,
    pub log2_min_luma_transform_block_size_minus2: u8,
    pub log2_diff_max_min_luma_transform_block_size: u8,
    pub max_transform_hierarchy_depth_inter: u8,
    pub max_transform_hierarchy_depth_intra: u8,
    pub num_short_term_ref_pic_sets: u8,
    pub num_long_term_ref_pics_sps: u8,
    pub pcm_sample_bit_depth_luma_minus1: u8,
    pub pcm_sample_bit_depth_chroma_minus1: u8,
    pub log2_min_pcm_luma_coding_block_size_minus3: u8,
    pub log2_diff_max_min_pcm_luma_coding_block_size: u8,
    pub reserved1: u8,
    pub reserved2: u8,
    pub palette_max_size: u8,
    pub delta_palette_max_predictor_size: u8,
    pub motion_vector_resolution_control_idc: u8,
    pub sps_num_palette_predictor_initializers_minus1: u8,
    pub conf_win_left_offset: u32,
    pub conf_win_right_offset: u32,
    pub conf_win_top_offset: u32,
    pub conf_win_bottom_offset: u32,
    pub pProfileTierLevel: *const StdVideoH265ProfileTierLevel,
    pub pDecPicBufMgr: *const StdVideoH265DecPicBufMgr,
    pub pScalingLists: *const StdVideoH265ScalingLists,
    pub pShortTermRefPicSet: *const StdVideoH265ShortTermRefPicSet,
    pub pLongTermRefPicsSps: *const StdVideoH265LongTermRefPicsSps,
    pub pSequenceParameterSetVui: *const StdVideoH265SequenceParameterSetVui,
    pub pPredictorPaletteEntries: *const StdVideoH265PredictorPaletteEntries,
}
impl Default for StdVideoH265SequenceParameterSet {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoH265SequenceParameterSet>() == 112);
    assert!(::core::mem::align_of::<StdVideoH265SequenceParameterSet>() == 8);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSet, flags) == 0);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSet, chroma_format_idc) == 4);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSet, pic_width_in_luma_samples) == 8);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSet, pic_height_in_luma_samples) == 12);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSet, sps_video_parameter_set_id) == 16);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSet, sps_max_sub_layers_minus1) == 17);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSet, sps_seq_parameter_set_id) == 18);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSet, bit_depth_luma_minus8) == 19);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSet, bit_depth_chroma_minus8) == 20);
    assert!(
        ::core::mem::offset_of!(StdVideoH265SequenceParameterSet, log2_max_pic_order_cnt_lsb_minus4) == 21
    );
    assert!(
        ::core::mem::offset_of!(StdVideoH265SequenceParameterSet, log2_min_luma_coding_block_size_minus3)
            == 22
    );
    assert!(
        ::core::mem::offset_of!(StdVideoH265SequenceParameterSet, log2_diff_max_min_luma_coding_block_size)
            == 23
    );
    assert!(
        ::core::mem::offset_of!(StdVideoH265SequenceParameterSet, log2_min_luma_transform_block_size_minus2)
            == 24
    );
    assert!(
        ::core::mem::offset_of!(
            StdVideoH265SequenceParameterSet,
            log2_diff_max_min_luma_transform_block_size
        ) == 25
    );
    assert!(
        ::core::mem::offset_of!(StdVideoH265SequenceParameterSet, max_transform_hierarchy_depth_inter) == 26
    );
    assert!(
        ::core::mem::offset_of!(StdVideoH265SequenceParameterSet, max_transform_hierarchy_depth_intra) == 27
    );
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSet, num_short_term_ref_pic_sets) == 28);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSet, num_long_term_ref_pics_sps) == 29);
    assert!(
        ::core::mem::offset_of!(StdVideoH265SequenceParameterSet, pcm_sample_bit_depth_luma_minus1) == 30
    );
    assert!(
        ::core::mem::offset_of!(StdVideoH265SequenceParameterSet, pcm_sample_bit_depth_chroma_minus1) == 31
    );
    assert!(
        ::core::mem::offset_of!(StdVideoH265SequenceParameterSet, log2_min_pcm_luma_coding_block_size_minus3)
            == 32
    );
    assert!(
        ::core::mem::offset_of!(
            StdVideoH265SequenceParameterSet,
            log2_diff_max_min_pcm_luma_coding_block_size
        ) == 33
    );
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSet, reserved1) == 34);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSet, reserved2) == 35);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSet, palette_max_size) == 36);
    assert!(
        ::core::mem::offset_of!(StdVideoH265SequenceParameterSet, delta_palette_max_predictor_size) == 37
    );
    assert!(
        ::core::mem::offset_of!(StdVideoH265SequenceParameterSet, motion_vector_resolution_control_idc) == 38
    );
    assert!(
        ::core::mem::offset_of!(
            StdVideoH265SequenceParameterSet,
            sps_num_palette_predictor_initializers_minus1
        ) == 39
    );
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSet, conf_win_left_offset) == 40);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSet, conf_win_right_offset) == 44);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSet, conf_win_top_offset) == 48);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSet, conf_win_bottom_offset) == 52);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSet, pProfileTierLevel) == 56);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSet, pDecPicBufMgr) == 64);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSet, pScalingLists) == 72);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSet, pShortTermRefPicSet) == 80);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSet, pLongTermRefPicsSps) == 88);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSet, pSequenceParameterSetVui) == 96);
    assert!(::core::mem::offset_of!(StdVideoH265SequenceParameterSet, pPredictorPaletteEntries) == 104);
};

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdVideoH265PpsFlags(pub u32);
impl StdVideoH265PpsFlags {
    #[inline]
    pub const fn with_dependent_slice_segments_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000001u32) | (v as u32))
    }
    #[inline]
    pub const fn dependent_slice_segments_enabled_flag(self) -> bool {
        (self.0 & 0x00000001u32) != 0
    }
    #[inline]
    pub const fn with_output_flag_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000002u32) | ((v as u32) << 1))
    }
    #[inline]
    pub const fn output_flag_present_flag(self) -> bool {
        (self.0 & 0x00000002u32) != 0
    }
    #[inline]
    pub const fn with_sign_data_hiding_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000004u32) | ((v as u32) << 2))
    }
    #[inline]
    pub const fn sign_data_hiding_enabled_flag(self) -> bool {
        (self.0 & 0x00000004u32) != 0
    }
    #[inline]
    pub const fn with_cabac_init_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000008u32) | ((v as u32) << 3))
    }
    #[inline]
    pub const fn cabac_init_present_flag(self) -> bool {
        (self.0 & 0x00000008u32) != 0
    }
    #[inline]
    pub const fn with_constrained_intra_pred_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000010u32) | ((v as u32) << 4))
    }
    #[inline]
    pub const fn constrained_intra_pred_flag(self) -> bool {
        (self.0 & 0x00000010u32) != 0
    }
    #[inline]
    pub const fn with_transform_skip_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000020u32) | ((v as u32) << 5))
    }
    #[inline]
    pub const fn transform_skip_enabled_flag(self) -> bool {
        (self.0 & 0x00000020u32) != 0
    }
    #[inline]
    pub const fn with_cu_qp_delta_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000040u32) | ((v as u32) << 6))
    }
    #[inline]
    pub const fn cu_qp_delta_enabled_flag(self) -> bool {
        (self.0 & 0x00000040u32) != 0
    }
    #[inline]
    pub const fn with_pps_slice_chroma_qp_offsets_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000080u32) | ((v as u32) << 7))
    }
    #[inline]
    pub const fn pps_slice_chroma_qp_offsets_present_flag(self) -> bool {
        (self.0 & 0x00000080u32) != 0
    }
    #[inline]
    pub const fn with_weighted_pred_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000100u32) | ((v as u32) << 8))
    }
    #[inline]
    pub const fn weighted_pred_flag(self) -> bool {
        (self.0 & 0x00000100u32) != 0
    }
    #[inline]
    pub const fn with_weighted_bipred_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000200u32) | ((v as u32) << 9))
    }
    #[inline]
    pub const fn weighted_bipred_flag(self) -> bool {
        (self.0 & 0x00000200u32) != 0
    }
    #[inline]
    pub const fn with_transquant_bypass_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000400u32) | ((v as u32) << 10))
    }
    #[inline]
    pub const fn transquant_bypass_enabled_flag(self) -> bool {
        (self.0 & 0x00000400u32) != 0
    }
    #[inline]
    pub const fn with_tiles_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000800u32) | ((v as u32) << 11))
    }
    #[inline]
    pub const fn tiles_enabled_flag(self) -> bool {
        (self.0 & 0x00000800u32) != 0
    }
    #[inline]
    pub const fn with_entropy_coding_sync_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00001000u32) | ((v as u32) << 12))
    }
    #[inline]
    pub const fn entropy_coding_sync_enabled_flag(self) -> bool {
        (self.0 & 0x00001000u32) != 0
    }
    #[inline]
    pub const fn with_uniform_spacing_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00002000u32) | ((v as u32) << 13))
    }
    #[inline]
    pub const fn uniform_spacing_flag(self) -> bool {
        (self.0 & 0x00002000u32) != 0
    }
    #[inline]
    pub const fn with_loop_filter_across_tiles_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00004000u32) | ((v as u32) << 14))
    }
    #[inline]
    pub const fn loop_filter_across_tiles_enabled_flag(self) -> bool {
        (self.0 & 0x00004000u32) != 0
    }
    #[inline]
    pub const fn with_pps_loop_filter_across_slices_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00008000u32) | ((v as u32) << 15))
    }
    #[inline]
    pub const fn pps_loop_filter_across_slices_enabled_flag(self) -> bool {
        (self.0 & 0x00008000u32) != 0
    }
    #[inline]
    pub const fn with_deblocking_filter_control_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00010000u32) | ((v as u32) << 16))
    }
    #[inline]
    pub const fn deblocking_filter_control_present_flag(self) -> bool {
        (self.0 & 0x00010000u32) != 0
    }
    #[inline]
    pub const fn with_deblocking_filter_override_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00020000u32) | ((v as u32) << 17))
    }
    #[inline]
    pub const fn deblocking_filter_override_enabled_flag(self) -> bool {
        (self.0 & 0x00020000u32) != 0
    }
    #[inline]
    pub const fn with_pps_deblocking_filter_disabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00040000u32) | ((v as u32) << 18))
    }
    #[inline]
    pub const fn pps_deblocking_filter_disabled_flag(self) -> bool {
        (self.0 & 0x00040000u32) != 0
    }
    #[inline]
    pub const fn with_pps_scaling_list_data_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00080000u32) | ((v as u32) << 19))
    }
    #[inline]
    pub const fn pps_scaling_list_data_present_flag(self) -> bool {
        (self.0 & 0x00080000u32) != 0
    }
    #[inline]
    pub const fn with_lists_modification_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00100000u32) | ((v as u32) << 20))
    }
    #[inline]
    pub const fn lists_modification_present_flag(self) -> bool {
        (self.0 & 0x00100000u32) != 0
    }
    #[inline]
    pub const fn with_slice_segment_header_extension_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00200000u32) | ((v as u32) << 21))
    }
    #[inline]
    pub const fn slice_segment_header_extension_present_flag(self) -> bool {
        (self.0 & 0x00200000u32) != 0
    }
    #[inline]
    pub const fn with_pps_extension_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00400000u32) | ((v as u32) << 22))
    }
    #[inline]
    pub const fn pps_extension_present_flag(self) -> bool {
        (self.0 & 0x00400000u32) != 0
    }
    #[inline]
    pub const fn with_cross_component_prediction_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00800000u32) | ((v as u32) << 23))
    }
    #[inline]
    pub const fn cross_component_prediction_enabled_flag(self) -> bool {
        (self.0 & 0x00800000u32) != 0
    }
    #[inline]
    pub const fn with_chroma_qp_offset_list_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x01000000u32) | ((v as u32) << 24))
    }
    #[inline]
    pub const fn chroma_qp_offset_list_enabled_flag(self) -> bool {
        (self.0 & 0x01000000u32) != 0
    }
    #[inline]
    pub const fn with_pps_curr_pic_ref_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x02000000u32) | ((v as u32) << 25))
    }
    #[inline]
    pub const fn pps_curr_pic_ref_enabled_flag(self) -> bool {
        (self.0 & 0x02000000u32) != 0
    }
    #[inline]
    pub const fn with_residual_adaptive_colour_transform_enabled_flag(self, v: bool) -> Self {
        Self((self.0 & !0x04000000u32) | ((v as u32) << 26))
    }
    #[inline]
    pub const fn residual_adaptive_colour_transform_enabled_flag(self) -> bool {
        (self.0 & 0x04000000u32) != 0
    }
    #[inline]
    pub const fn with_pps_slice_act_qp_offsets_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x08000000u32) | ((v as u32) << 27))
    }
    #[inline]
    pub const fn pps_slice_act_qp_offsets_present_flag(self) -> bool {
        (self.0 & 0x08000000u32) != 0
    }
    #[inline]
    pub const fn with_pps_palette_predictor_initializers_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x10000000u32) | ((v as u32) << 28))
    }
    #[inline]
    pub const fn pps_palette_predictor_initializers_present_flag(self) -> bool {
        (self.0 & 0x10000000u32) != 0
    }
    #[inline]
    pub const fn with_monochrome_palette_flag(self, v: bool) -> Self {
        Self((self.0 & !0x20000000u32) | ((v as u32) << 29))
    }
    #[inline]
    pub const fn monochrome_palette_flag(self) -> bool {
        (self.0 & 0x20000000u32) != 0
    }
    #[inline]
    pub const fn with_pps_range_extension_flag(self, v: bool) -> Self {
        Self((self.0 & !0x40000000u32) | ((v as u32) << 30))
    }
    #[inline]
    pub const fn pps_range_extension_flag(self) -> bool {
        (self.0 & 0x40000000u32) != 0
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoH265PpsFlags>() == 4);
    assert!(::core::mem::align_of::<StdVideoH265PpsFlags>() == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoH265PictureParameterSet {
    pub flags: StdVideoH265PpsFlags,
    pub pps_pic_parameter_set_id: u8,
    pub pps_seq_parameter_set_id: u8,
    pub sps_video_parameter_set_id: u8,
    pub num_extra_slice_header_bits: u8,
    pub num_ref_idx_l0_default_active_minus1: u8,
    pub num_ref_idx_l1_default_active_minus1: u8,
    pub init_qp_minus26: i8,
    pub diff_cu_qp_delta_depth: u8,
    pub pps_cb_qp_offset: i8,
    pub pps_cr_qp_offset: i8,
    pub pps_beta_offset_div2: i8,
    pub pps_tc_offset_div2: i8,
    pub log2_parallel_merge_level_minus2: u8,
    pub log2_max_transform_skip_block_size_minus2: u8,
    pub diff_cu_chroma_qp_offset_depth: u8,
    pub chroma_qp_offset_list_len_minus1: u8,
    pub cb_qp_offset_list: [i8; STD_VIDEO_H265_CHROMA_QP_OFFSET_LIST_SIZE],
    pub cr_qp_offset_list: [i8; STD_VIDEO_H265_CHROMA_QP_OFFSET_LIST_SIZE],
    pub log2_sao_offset_scale_luma: u8,
    pub log2_sao_offset_scale_chroma: u8,
    pub pps_act_y_qp_offset_plus5: i8,
    pub pps_act_cb_qp_offset_plus5: i8,
    pub pps_act_cr_qp_offset_plus3: i8,
    pub pps_num_palette_predictor_initializers: u8,
    pub luma_bit_depth_entry_minus8: u8,
    pub chroma_bit_depth_entry_minus8: u8,
    pub num_tile_columns_minus1: u8,
    pub num_tile_rows_minus1: u8,
    pub reserved1: u8,
    pub reserved2: u8,
    pub column_width_minus1: [u16; STD_VIDEO_H265_CHROMA_QP_OFFSET_TILE_COLS_LIST_SIZE],
    pub row_height_minus1: [u16; STD_VIDEO_H265_CHROMA_QP_OFFSET_TILE_ROWS_LIST_SIZE],
    pub reserved3: u32,
    pub pScalingLists: *const StdVideoH265ScalingLists,
    pub pPredictorPaletteEntries: *const StdVideoH265PredictorPaletteEntries,
}
impl Default for StdVideoH265PictureParameterSet {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoH265PictureParameterSet>() == 144);
    assert!(::core::mem::align_of::<StdVideoH265PictureParameterSet>() == 8);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, flags) == 0);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, pps_pic_parameter_set_id) == 4);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, pps_seq_parameter_set_id) == 5);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, sps_video_parameter_set_id) == 6);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, num_extra_slice_header_bits) == 7);
    assert!(
        ::core::mem::offset_of!(StdVideoH265PictureParameterSet, num_ref_idx_l0_default_active_minus1) == 8
    );
    assert!(
        ::core::mem::offset_of!(StdVideoH265PictureParameterSet, num_ref_idx_l1_default_active_minus1) == 9
    );
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, init_qp_minus26) == 10);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, diff_cu_qp_delta_depth) == 11);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, pps_cb_qp_offset) == 12);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, pps_cr_qp_offset) == 13);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, pps_beta_offset_div2) == 14);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, pps_tc_offset_div2) == 15);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, log2_parallel_merge_level_minus2) == 16);
    assert!(
        ::core::mem::offset_of!(StdVideoH265PictureParameterSet, log2_max_transform_skip_block_size_minus2)
            == 17
    );
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, diff_cu_chroma_qp_offset_depth) == 18);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, chroma_qp_offset_list_len_minus1) == 19);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, cb_qp_offset_list) == 20);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, cr_qp_offset_list) == 26);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, log2_sao_offset_scale_luma) == 32);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, log2_sao_offset_scale_chroma) == 33);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, pps_act_y_qp_offset_plus5) == 34);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, pps_act_cb_qp_offset_plus5) == 35);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, pps_act_cr_qp_offset_plus3) == 36);
    assert!(
        ::core::mem::offset_of!(StdVideoH265PictureParameterSet, pps_num_palette_predictor_initializers)
            == 37
    );
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, luma_bit_depth_entry_minus8) == 38);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, chroma_bit_depth_entry_minus8) == 39);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, num_tile_columns_minus1) == 40);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, num_tile_rows_minus1) == 41);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, reserved1) == 42);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, reserved2) == 43);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, column_width_minus1) == 44);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, row_height_minus1) == 82);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, reserved3) == 124);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, pScalingLists) == 128);
    assert!(::core::mem::offset_of!(StdVideoH265PictureParameterSet, pPredictorPaletteEntries) == 136);
};

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdVideoDecodeH265PictureInfoFlags(pub u32);
impl StdVideoDecodeH265PictureInfoFlags {
    #[inline]
    pub const fn with_IrapPicFlag(self, v: bool) -> Self {
        Self((self.0 & !0x00000001u32) | (v as u32))
    }
    #[inline]
    pub const fn IrapPicFlag(self) -> bool {
        (self.0 & 0x00000001u32) != 0
    }
    #[inline]
    pub const fn with_IdrPicFlag(self, v: bool) -> Self {
        Self((self.0 & !0x00000002u32) | ((v as u32) << 1))
    }
    #[inline]
    pub const fn IdrPicFlag(self) -> bool {
        (self.0 & 0x00000002u32) != 0
    }
    #[inline]
    pub const fn with_IsReference(self, v: bool) -> Self {
        Self((self.0 & !0x00000004u32) | ((v as u32) << 2))
    }
    #[inline]
    pub const fn IsReference(self) -> bool {
        (self.0 & 0x00000004u32) != 0
    }
    #[inline]
    pub const fn with_short_term_ref_pic_set_sps_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000008u32) | ((v as u32) << 3))
    }
    #[inline]
    pub const fn short_term_ref_pic_set_sps_flag(self) -> bool {
        (self.0 & 0x00000008u32) != 0
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoDecodeH265PictureInfoFlags>() == 4);
    assert!(::core::mem::align_of::<StdVideoDecodeH265PictureInfoFlags>() == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoDecodeH265PictureInfo {
    pub flags: StdVideoDecodeH265PictureInfoFlags,
    pub sps_video_parameter_set_id: u8,
    pub pps_seq_parameter_set_id: u8,
    pub pps_pic_parameter_set_id: u8,
    pub NumDeltaPocsOfRefRpsIdx: u8,
    pub PicOrderCntVal: i32,
    pub NumBitsForSTRefPicSetInSlice: u16,
    pub reserved: u16,
    pub RefPicSetStCurrBefore: [u8; STD_VIDEO_DECODE_H265_REF_PIC_SET_LIST_SIZE],
    pub RefPicSetStCurrAfter: [u8; STD_VIDEO_DECODE_H265_REF_PIC_SET_LIST_SIZE],
    pub RefPicSetLtCurr: [u8; STD_VIDEO_DECODE_H265_REF_PIC_SET_LIST_SIZE],
}
impl Default for StdVideoDecodeH265PictureInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoDecodeH265PictureInfo>() == 40);
    assert!(::core::mem::align_of::<StdVideoDecodeH265PictureInfo>() == 4);
    assert!(::core::mem::offset_of!(StdVideoDecodeH265PictureInfo, flags) == 0);
    assert!(::core::mem::offset_of!(StdVideoDecodeH265PictureInfo, sps_video_parameter_set_id) == 4);
    assert!(::core::mem::offset_of!(StdVideoDecodeH265PictureInfo, pps_seq_parameter_set_id) == 5);
    assert!(::core::mem::offset_of!(StdVideoDecodeH265PictureInfo, pps_pic_parameter_set_id) == 6);
    assert!(::core::mem::offset_of!(StdVideoDecodeH265PictureInfo, NumDeltaPocsOfRefRpsIdx) == 7);
    assert!(::core::mem::offset_of!(StdVideoDecodeH265PictureInfo, PicOrderCntVal) == 8);
    assert!(::core::mem::offset_of!(StdVideoDecodeH265PictureInfo, NumBitsForSTRefPicSetInSlice) == 12);
    assert!(::core::mem::offset_of!(StdVideoDecodeH265PictureInfo, reserved) == 14);
    assert!(::core::mem::offset_of!(StdVideoDecodeH265PictureInfo, RefPicSetStCurrBefore) == 16);
    assert!(::core::mem::offset_of!(StdVideoDecodeH265PictureInfo, RefPicSetStCurrAfter) == 24);
    assert!(::core::mem::offset_of!(StdVideoDecodeH265PictureInfo, RefPicSetLtCurr) == 32);
};

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdVideoDecodeH265ReferenceInfoFlags(pub u32);
impl StdVideoDecodeH265ReferenceInfoFlags {
    #[inline]
    pub const fn with_used_for_long_term_reference(self, v: bool) -> Self {
        Self((self.0 & !0x00000001u32) | (v as u32))
    }
    #[inline]
    pub const fn used_for_long_term_reference(self) -> bool {
        (self.0 & 0x00000001u32) != 0
    }
    #[inline]
    pub const fn with_unused_for_reference(self, v: bool) -> Self {
        Self((self.0 & !0x00000002u32) | ((v as u32) << 1))
    }
    #[inline]
    pub const fn unused_for_reference(self) -> bool {
        (self.0 & 0x00000002u32) != 0
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoDecodeH265ReferenceInfoFlags>() == 4);
    assert!(::core::mem::align_of::<StdVideoDecodeH265ReferenceInfoFlags>() == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoDecodeH265ReferenceInfo {
    pub flags: StdVideoDecodeH265ReferenceInfoFlags,
    pub PicOrderCntVal: i32,
}
impl Default for StdVideoDecodeH265ReferenceInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoDecodeH265ReferenceInfo>() == 8);
    assert!(::core::mem::align_of::<StdVideoDecodeH265ReferenceInfo>() == 4);
    assert!(::core::mem::offset_of!(StdVideoDecodeH265ReferenceInfo, flags) == 0);
    assert!(::core::mem::offset_of!(StdVideoDecodeH265ReferenceInfo, PicOrderCntVal) == 4);
};

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdVideoAV1ColorConfigFlags(pub u32);
impl StdVideoAV1ColorConfigFlags {
    #[inline]
    pub const fn with_mono_chrome(self, v: bool) -> Self {
        Self((self.0 & !0x00000001u32) | (v as u32))
    }
    #[inline]
    pub const fn mono_chrome(self) -> bool {
        (self.0 & 0x00000001u32) != 0
    }
    #[inline]
    pub const fn with_color_range(self, v: bool) -> Self {
        Self((self.0 & !0x00000002u32) | ((v as u32) << 1))
    }
    #[inline]
    pub const fn color_range(self) -> bool {
        (self.0 & 0x00000002u32) != 0
    }
    #[inline]
    pub const fn with_separate_uv_delta_q(self, v: bool) -> Self {
        Self((self.0 & !0x00000004u32) | ((v as u32) << 2))
    }
    #[inline]
    pub const fn separate_uv_delta_q(self) -> bool {
        (self.0 & 0x00000004u32) != 0
    }
    #[inline]
    pub const fn with_color_description_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000008u32) | ((v as u32) << 3))
    }
    #[inline]
    pub const fn color_description_present_flag(self) -> bool {
        (self.0 & 0x00000008u32) != 0
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoAV1ColorConfigFlags>() == 4);
    assert!(::core::mem::align_of::<StdVideoAV1ColorConfigFlags>() == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoAV1ColorConfig {
    pub flags: StdVideoAV1ColorConfigFlags,
    pub BitDepth: u8,
    pub subsampling_x: u8,
    pub subsampling_y: u8,
    pub reserved1: u8,
    pub color_primaries: StdVideoAV1ColorPrimaries,
    pub transfer_characteristics: StdVideoAV1TransferCharacteristics,
    pub matrix_coefficients: StdVideoAV1MatrixCoefficients,
    pub chroma_sample_position: StdVideoAV1ChromaSamplePosition,
}
impl Default for StdVideoAV1ColorConfig {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoAV1ColorConfig>() == 24);
    assert!(::core::mem::align_of::<StdVideoAV1ColorConfig>() == 4);
    assert!(::core::mem::offset_of!(StdVideoAV1ColorConfig, flags) == 0);
    assert!(::core::mem::offset_of!(StdVideoAV1ColorConfig, BitDepth) == 4);
    assert!(::core::mem::offset_of!(StdVideoAV1ColorConfig, subsampling_x) == 5);
    assert!(::core::mem::offset_of!(StdVideoAV1ColorConfig, subsampling_y) == 6);
    assert!(::core::mem::offset_of!(StdVideoAV1ColorConfig, reserved1) == 7);
    assert!(::core::mem::offset_of!(StdVideoAV1ColorConfig, color_primaries) == 8);
    assert!(::core::mem::offset_of!(StdVideoAV1ColorConfig, transfer_characteristics) == 12);
    assert!(::core::mem::offset_of!(StdVideoAV1ColorConfig, matrix_coefficients) == 16);
    assert!(::core::mem::offset_of!(StdVideoAV1ColorConfig, chroma_sample_position) == 20);
};

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdVideoAV1TimingInfoFlags(pub u32);
impl StdVideoAV1TimingInfoFlags {
    #[inline]
    pub const fn with_equal_picture_interval(self, v: bool) -> Self {
        Self((self.0 & !0x00000001u32) | (v as u32))
    }
    #[inline]
    pub const fn equal_picture_interval(self) -> bool {
        (self.0 & 0x00000001u32) != 0
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoAV1TimingInfoFlags>() == 4);
    assert!(::core::mem::align_of::<StdVideoAV1TimingInfoFlags>() == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoAV1TimingInfo {
    pub flags: StdVideoAV1TimingInfoFlags,
    pub num_units_in_display_tick: u32,
    pub time_scale: u32,
    pub num_ticks_per_picture_minus_1: u32,
}
impl Default for StdVideoAV1TimingInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoAV1TimingInfo>() == 16);
    assert!(::core::mem::align_of::<StdVideoAV1TimingInfo>() == 4);
    assert!(::core::mem::offset_of!(StdVideoAV1TimingInfo, flags) == 0);
    assert!(::core::mem::offset_of!(StdVideoAV1TimingInfo, num_units_in_display_tick) == 4);
    assert!(::core::mem::offset_of!(StdVideoAV1TimingInfo, time_scale) == 8);
    assert!(::core::mem::offset_of!(StdVideoAV1TimingInfo, num_ticks_per_picture_minus_1) == 12);
};

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdVideoAV1LoopFilterFlags(pub u32);
impl StdVideoAV1LoopFilterFlags {
    #[inline]
    pub const fn with_loop_filter_delta_enabled(self, v: bool) -> Self {
        Self((self.0 & !0x00000001u32) | (v as u32))
    }
    #[inline]
    pub const fn loop_filter_delta_enabled(self) -> bool {
        (self.0 & 0x00000001u32) != 0
    }
    #[inline]
    pub const fn with_loop_filter_delta_update(self, v: bool) -> Self {
        Self((self.0 & !0x00000002u32) | ((v as u32) << 1))
    }
    #[inline]
    pub const fn loop_filter_delta_update(self) -> bool {
        (self.0 & 0x00000002u32) != 0
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoAV1LoopFilterFlags>() == 4);
    assert!(::core::mem::align_of::<StdVideoAV1LoopFilterFlags>() == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoAV1LoopFilter {
    pub flags: StdVideoAV1LoopFilterFlags,
    pub loop_filter_level: [u8; STD_VIDEO_AV1_MAX_LOOP_FILTER_STRENGTHS],
    pub loop_filter_sharpness: u8,
    pub update_ref_delta: u8,
    pub loop_filter_ref_deltas: [i8; STD_VIDEO_AV1_TOTAL_REFS_PER_FRAME],
    pub update_mode_delta: u8,
    pub loop_filter_mode_deltas: [i8; STD_VIDEO_AV1_LOOP_FILTER_ADJUSTMENTS],
}
impl Default for StdVideoAV1LoopFilter {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoAV1LoopFilter>() == 24);
    assert!(::core::mem::align_of::<StdVideoAV1LoopFilter>() == 4);
    assert!(::core::mem::offset_of!(StdVideoAV1LoopFilter, flags) == 0);
    assert!(::core::mem::offset_of!(StdVideoAV1LoopFilter, loop_filter_level) == 4);
    assert!(::core::mem::offset_of!(StdVideoAV1LoopFilter, loop_filter_sharpness) == 8);
    assert!(::core::mem::offset_of!(StdVideoAV1LoopFilter, update_ref_delta) == 9);
    assert!(::core::mem::offset_of!(StdVideoAV1LoopFilter, loop_filter_ref_deltas) == 10);
    assert!(::core::mem::offset_of!(StdVideoAV1LoopFilter, update_mode_delta) == 18);
    assert!(::core::mem::offset_of!(StdVideoAV1LoopFilter, loop_filter_mode_deltas) == 19);
};

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdVideoAV1QuantizationFlags(pub u32);
impl StdVideoAV1QuantizationFlags {
    #[inline]
    pub const fn with_using_qmatrix(self, v: bool) -> Self {
        Self((self.0 & !0x00000001u32) | (v as u32))
    }
    #[inline]
    pub const fn using_qmatrix(self) -> bool {
        (self.0 & 0x00000001u32) != 0
    }
    #[inline]
    pub const fn with_diff_uv_delta(self, v: bool) -> Self {
        Self((self.0 & !0x00000002u32) | ((v as u32) << 1))
    }
    #[inline]
    pub const fn diff_uv_delta(self) -> bool {
        (self.0 & 0x00000002u32) != 0
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoAV1QuantizationFlags>() == 4);
    assert!(::core::mem::align_of::<StdVideoAV1QuantizationFlags>() == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoAV1Quantization {
    pub flags: StdVideoAV1QuantizationFlags,
    pub base_q_idx: u8,
    pub DeltaQYDc: i8,
    pub DeltaQUDc: i8,
    pub DeltaQUAc: i8,
    pub DeltaQVDc: i8,
    pub DeltaQVAc: i8,
    pub qm_y: u8,
    pub qm_u: u8,
    pub qm_v: u8,
}
impl Default for StdVideoAV1Quantization {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoAV1Quantization>() == 16);
    assert!(::core::mem::align_of::<StdVideoAV1Quantization>() == 4);
    assert!(::core::mem::offset_of!(StdVideoAV1Quantization, flags) == 0);
    assert!(::core::mem::offset_of!(StdVideoAV1Quantization, base_q_idx) == 4);
    assert!(::core::mem::offset_of!(StdVideoAV1Quantization, DeltaQYDc) == 5);
    assert!(::core::mem::offset_of!(StdVideoAV1Quantization, DeltaQUDc) == 6);
    assert!(::core::mem::offset_of!(StdVideoAV1Quantization, DeltaQUAc) == 7);
    assert!(::core::mem::offset_of!(StdVideoAV1Quantization, DeltaQVDc) == 8);
    assert!(::core::mem::offset_of!(StdVideoAV1Quantization, DeltaQVAc) == 9);
    assert!(::core::mem::offset_of!(StdVideoAV1Quantization, qm_y) == 10);
    assert!(::core::mem::offset_of!(StdVideoAV1Quantization, qm_u) == 11);
    assert!(::core::mem::offset_of!(StdVideoAV1Quantization, qm_v) == 12);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoAV1Segmentation {
    pub FeatureEnabled: [u8; STD_VIDEO_AV1_MAX_SEGMENTS],
    pub FeatureData: [[i16; STD_VIDEO_AV1_SEG_LVL_MAX]; STD_VIDEO_AV1_MAX_SEGMENTS],
}
impl Default for StdVideoAV1Segmentation {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoAV1Segmentation>() == 136);
    assert!(::core::mem::align_of::<StdVideoAV1Segmentation>() == 2);
    assert!(::core::mem::offset_of!(StdVideoAV1Segmentation, FeatureEnabled) == 0);
    assert!(::core::mem::offset_of!(StdVideoAV1Segmentation, FeatureData) == 8);
};

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdVideoAV1TileInfoFlags(pub u32);
impl StdVideoAV1TileInfoFlags {
    #[inline]
    pub const fn with_uniform_tile_spacing_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000001u32) | (v as u32))
    }
    #[inline]
    pub const fn uniform_tile_spacing_flag(self) -> bool {
        (self.0 & 0x00000001u32) != 0
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoAV1TileInfoFlags>() == 4);
    assert!(::core::mem::align_of::<StdVideoAV1TileInfoFlags>() == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoAV1TileInfo {
    pub flags: StdVideoAV1TileInfoFlags,
    pub TileCols: u8,
    pub TileRows: u8,
    pub context_update_tile_id: u16,
    pub tile_size_bytes_minus_1: u8,
    pub reserved1: [u8; 7],
    pub pMiColStarts: *const u16,
    pub pMiRowStarts: *const u16,
    pub pWidthInSbsMinus1: *const u16,
    pub pHeightInSbsMinus1: *const u16,
}
impl Default for StdVideoAV1TileInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoAV1TileInfo>() == 48);
    assert!(::core::mem::align_of::<StdVideoAV1TileInfo>() == 8);
    assert!(::core::mem::offset_of!(StdVideoAV1TileInfo, flags) == 0);
    assert!(::core::mem::offset_of!(StdVideoAV1TileInfo, TileCols) == 4);
    assert!(::core::mem::offset_of!(StdVideoAV1TileInfo, TileRows) == 5);
    assert!(::core::mem::offset_of!(StdVideoAV1TileInfo, context_update_tile_id) == 6);
    assert!(::core::mem::offset_of!(StdVideoAV1TileInfo, tile_size_bytes_minus_1) == 8);
    assert!(::core::mem::offset_of!(StdVideoAV1TileInfo, reserved1) == 9);
    assert!(::core::mem::offset_of!(StdVideoAV1TileInfo, pMiColStarts) == 16);
    assert!(::core::mem::offset_of!(StdVideoAV1TileInfo, pMiRowStarts) == 24);
    assert!(::core::mem::offset_of!(StdVideoAV1TileInfo, pWidthInSbsMinus1) == 32);
    assert!(::core::mem::offset_of!(StdVideoAV1TileInfo, pHeightInSbsMinus1) == 40);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoAV1CDEF {
    pub cdef_damping_minus_3: u8,
    pub cdef_bits: u8,
    pub cdef_y_pri_strength: [u8; STD_VIDEO_AV1_MAX_CDEF_FILTER_STRENGTHS],
    pub cdef_y_sec_strength: [u8; STD_VIDEO_AV1_MAX_CDEF_FILTER_STRENGTHS],
    pub cdef_uv_pri_strength: [u8; STD_VIDEO_AV1_MAX_CDEF_FILTER_STRENGTHS],
    pub cdef_uv_sec_strength: [u8; STD_VIDEO_AV1_MAX_CDEF_FILTER_STRENGTHS],
}
impl Default for StdVideoAV1CDEF {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoAV1CDEF>() == 34);
    assert!(::core::mem::align_of::<StdVideoAV1CDEF>() == 1);
    assert!(::core::mem::offset_of!(StdVideoAV1CDEF, cdef_damping_minus_3) == 0);
    assert!(::core::mem::offset_of!(StdVideoAV1CDEF, cdef_bits) == 1);
    assert!(::core::mem::offset_of!(StdVideoAV1CDEF, cdef_y_pri_strength) == 2);
    assert!(::core::mem::offset_of!(StdVideoAV1CDEF, cdef_y_sec_strength) == 10);
    assert!(::core::mem::offset_of!(StdVideoAV1CDEF, cdef_uv_pri_strength) == 18);
    assert!(::core::mem::offset_of!(StdVideoAV1CDEF, cdef_uv_sec_strength) == 26);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoAV1LoopRestoration {
    pub FrameRestorationType: [StdVideoAV1FrameRestorationType; STD_VIDEO_AV1_MAX_NUM_PLANES],
    pub LoopRestorationSize: [u16; STD_VIDEO_AV1_MAX_NUM_PLANES],
}
impl Default for StdVideoAV1LoopRestoration {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoAV1LoopRestoration>() == 20);
    assert!(::core::mem::align_of::<StdVideoAV1LoopRestoration>() == 4);
    assert!(::core::mem::offset_of!(StdVideoAV1LoopRestoration, FrameRestorationType) == 0);
    assert!(::core::mem::offset_of!(StdVideoAV1LoopRestoration, LoopRestorationSize) == 12);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoAV1GlobalMotion {
    pub GmType: [u8; STD_VIDEO_AV1_NUM_REF_FRAMES],
    pub gm_params: [[i32; STD_VIDEO_AV1_GLOBAL_MOTION_PARAMS]; STD_VIDEO_AV1_NUM_REF_FRAMES],
}
impl Default for StdVideoAV1GlobalMotion {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoAV1GlobalMotion>() == 200);
    assert!(::core::mem::align_of::<StdVideoAV1GlobalMotion>() == 4);
    assert!(::core::mem::offset_of!(StdVideoAV1GlobalMotion, GmType) == 0);
    assert!(::core::mem::offset_of!(StdVideoAV1GlobalMotion, gm_params) == 8);
};

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdVideoAV1FilmGrainFlags(pub u32);
impl StdVideoAV1FilmGrainFlags {
    #[inline]
    pub const fn with_chroma_scaling_from_luma(self, v: bool) -> Self {
        Self((self.0 & !0x00000001u32) | (v as u32))
    }
    #[inline]
    pub const fn chroma_scaling_from_luma(self) -> bool {
        (self.0 & 0x00000001u32) != 0
    }
    #[inline]
    pub const fn with_overlap_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000002u32) | ((v as u32) << 1))
    }
    #[inline]
    pub const fn overlap_flag(self) -> bool {
        (self.0 & 0x00000002u32) != 0
    }
    #[inline]
    pub const fn with_clip_to_restricted_range(self, v: bool) -> Self {
        Self((self.0 & !0x00000004u32) | ((v as u32) << 2))
    }
    #[inline]
    pub const fn clip_to_restricted_range(self) -> bool {
        (self.0 & 0x00000004u32) != 0
    }
    #[inline]
    pub const fn with_update_grain(self, v: bool) -> Self {
        Self((self.0 & !0x00000008u32) | ((v as u32) << 3))
    }
    #[inline]
    pub const fn update_grain(self) -> bool {
        (self.0 & 0x00000008u32) != 0
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoAV1FilmGrainFlags>() == 4);
    assert!(::core::mem::align_of::<StdVideoAV1FilmGrainFlags>() == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoAV1FilmGrain {
    pub flags: StdVideoAV1FilmGrainFlags,
    pub grain_scaling_minus_8: u8,
    pub ar_coeff_lag: u8,
    pub ar_coeff_shift_minus_6: u8,
    pub grain_scale_shift: u8,
    pub grain_seed: u16,
    pub film_grain_params_ref_idx: u8,
    pub num_y_points: u8,
    pub point_y_value: [u8; STD_VIDEO_AV1_MAX_NUM_Y_POINTS],
    pub point_y_scaling: [u8; STD_VIDEO_AV1_MAX_NUM_Y_POINTS],
    pub num_cb_points: u8,
    pub point_cb_value: [u8; STD_VIDEO_AV1_MAX_NUM_CB_POINTS],
    pub point_cb_scaling: [u8; STD_VIDEO_AV1_MAX_NUM_CB_POINTS],
    pub num_cr_points: u8,
    pub point_cr_value: [u8; STD_VIDEO_AV1_MAX_NUM_CR_POINTS],
    pub point_cr_scaling: [u8; STD_VIDEO_AV1_MAX_NUM_CR_POINTS],
    pub ar_coeffs_y_plus_128: [i8; STD_VIDEO_AV1_MAX_NUM_POS_LUMA],
    pub ar_coeffs_cb_plus_128: [i8; STD_VIDEO_AV1_MAX_NUM_POS_CHROMA],
    pub ar_coeffs_cr_plus_128: [i8; STD_VIDEO_AV1_MAX_NUM_POS_CHROMA],
    pub cb_mult: u8,
    pub cb_luma_mult: u8,
    pub cb_offset: u16,
    pub cr_mult: u8,
    pub cr_luma_mult: u8,
    pub cr_offset: u16,
}
impl Default for StdVideoAV1FilmGrain {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoAV1FilmGrain>() == 164);
    assert!(::core::mem::align_of::<StdVideoAV1FilmGrain>() == 4);
    assert!(::core::mem::offset_of!(StdVideoAV1FilmGrain, flags) == 0);
    assert!(::core::mem::offset_of!(StdVideoAV1FilmGrain, grain_scaling_minus_8) == 4);
    assert!(::core::mem::offset_of!(StdVideoAV1FilmGrain, ar_coeff_lag) == 5);
    assert!(::core::mem::offset_of!(StdVideoAV1FilmGrain, ar_coeff_shift_minus_6) == 6);
    assert!(::core::mem::offset_of!(StdVideoAV1FilmGrain, grain_scale_shift) == 7);
    assert!(::core::mem::offset_of!(StdVideoAV1FilmGrain, grain_seed) == 8);
    assert!(::core::mem::offset_of!(StdVideoAV1FilmGrain, film_grain_params_ref_idx) == 10);
    assert!(::core::mem::offset_of!(StdVideoAV1FilmGrain, num_y_points) == 11);
    assert!(::core::mem::offset_of!(StdVideoAV1FilmGrain, point_y_value) == 12);
    assert!(::core::mem::offset_of!(StdVideoAV1FilmGrain, point_y_scaling) == 26);
    assert!(::core::mem::offset_of!(StdVideoAV1FilmGrain, num_cb_points) == 40);
    assert!(::core::mem::offset_of!(StdVideoAV1FilmGrain, point_cb_value) == 41);
    assert!(::core::mem::offset_of!(StdVideoAV1FilmGrain, point_cb_scaling) == 51);
    assert!(::core::mem::offset_of!(StdVideoAV1FilmGrain, num_cr_points) == 61);
    assert!(::core::mem::offset_of!(StdVideoAV1FilmGrain, point_cr_value) == 62);
    assert!(::core::mem::offset_of!(StdVideoAV1FilmGrain, point_cr_scaling) == 72);
    assert!(::core::mem::offset_of!(StdVideoAV1FilmGrain, ar_coeffs_y_plus_128) == 82);
    assert!(::core::mem::offset_of!(StdVideoAV1FilmGrain, ar_coeffs_cb_plus_128) == 106);
    assert!(::core::mem::offset_of!(StdVideoAV1FilmGrain, ar_coeffs_cr_plus_128) == 131);
    assert!(::core::mem::offset_of!(StdVideoAV1FilmGrain, cb_mult) == 156);
    assert!(::core::mem::offset_of!(StdVideoAV1FilmGrain, cb_luma_mult) == 157);
    assert!(::core::mem::offset_of!(StdVideoAV1FilmGrain, cb_offset) == 158);
    assert!(::core::mem::offset_of!(StdVideoAV1FilmGrain, cr_mult) == 160);
    assert!(::core::mem::offset_of!(StdVideoAV1FilmGrain, cr_luma_mult) == 161);
    assert!(::core::mem::offset_of!(StdVideoAV1FilmGrain, cr_offset) == 162);
};

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdVideoAV1SequenceHeaderFlags(pub u32);
impl StdVideoAV1SequenceHeaderFlags {
    #[inline]
    pub const fn with_still_picture(self, v: bool) -> Self {
        Self((self.0 & !0x00000001u32) | (v as u32))
    }
    #[inline]
    pub const fn still_picture(self) -> bool {
        (self.0 & 0x00000001u32) != 0
    }
    #[inline]
    pub const fn with_reduced_still_picture_header(self, v: bool) -> Self {
        Self((self.0 & !0x00000002u32) | ((v as u32) << 1))
    }
    #[inline]
    pub const fn reduced_still_picture_header(self) -> bool {
        (self.0 & 0x00000002u32) != 0
    }
    #[inline]
    pub const fn with_use_128x128_superblock(self, v: bool) -> Self {
        Self((self.0 & !0x00000004u32) | ((v as u32) << 2))
    }
    #[inline]
    pub const fn use_128x128_superblock(self) -> bool {
        (self.0 & 0x00000004u32) != 0
    }
    #[inline]
    pub const fn with_enable_filter_intra(self, v: bool) -> Self {
        Self((self.0 & !0x00000008u32) | ((v as u32) << 3))
    }
    #[inline]
    pub const fn enable_filter_intra(self) -> bool {
        (self.0 & 0x00000008u32) != 0
    }
    #[inline]
    pub const fn with_enable_intra_edge_filter(self, v: bool) -> Self {
        Self((self.0 & !0x00000010u32) | ((v as u32) << 4))
    }
    #[inline]
    pub const fn enable_intra_edge_filter(self) -> bool {
        (self.0 & 0x00000010u32) != 0
    }
    #[inline]
    pub const fn with_enable_interintra_compound(self, v: bool) -> Self {
        Self((self.0 & !0x00000020u32) | ((v as u32) << 5))
    }
    #[inline]
    pub const fn enable_interintra_compound(self) -> bool {
        (self.0 & 0x00000020u32) != 0
    }
    #[inline]
    pub const fn with_enable_masked_compound(self, v: bool) -> Self {
        Self((self.0 & !0x00000040u32) | ((v as u32) << 6))
    }
    #[inline]
    pub const fn enable_masked_compound(self) -> bool {
        (self.0 & 0x00000040u32) != 0
    }
    #[inline]
    pub const fn with_enable_warped_motion(self, v: bool) -> Self {
        Self((self.0 & !0x00000080u32) | ((v as u32) << 7))
    }
    #[inline]
    pub const fn enable_warped_motion(self) -> bool {
        (self.0 & 0x00000080u32) != 0
    }
    #[inline]
    pub const fn with_enable_dual_filter(self, v: bool) -> Self {
        Self((self.0 & !0x00000100u32) | ((v as u32) << 8))
    }
    #[inline]
    pub const fn enable_dual_filter(self) -> bool {
        (self.0 & 0x00000100u32) != 0
    }
    #[inline]
    pub const fn with_enable_order_hint(self, v: bool) -> Self {
        Self((self.0 & !0x00000200u32) | ((v as u32) << 9))
    }
    #[inline]
    pub const fn enable_order_hint(self) -> bool {
        (self.0 & 0x00000200u32) != 0
    }
    #[inline]
    pub const fn with_enable_jnt_comp(self, v: bool) -> Self {
        Self((self.0 & !0x00000400u32) | ((v as u32) << 10))
    }
    #[inline]
    pub const fn enable_jnt_comp(self) -> bool {
        (self.0 & 0x00000400u32) != 0
    }
    #[inline]
    pub const fn with_enable_ref_frame_mvs(self, v: bool) -> Self {
        Self((self.0 & !0x00000800u32) | ((v as u32) << 11))
    }
    #[inline]
    pub const fn enable_ref_frame_mvs(self) -> bool {
        (self.0 & 0x00000800u32) != 0
    }
    #[inline]
    pub const fn with_frame_id_numbers_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00001000u32) | ((v as u32) << 12))
    }
    #[inline]
    pub const fn frame_id_numbers_present_flag(self) -> bool {
        (self.0 & 0x00001000u32) != 0
    }
    #[inline]
    pub const fn with_enable_superres(self, v: bool) -> Self {
        Self((self.0 & !0x00002000u32) | ((v as u32) << 13))
    }
    #[inline]
    pub const fn enable_superres(self) -> bool {
        (self.0 & 0x00002000u32) != 0
    }
    #[inline]
    pub const fn with_enable_cdef(self, v: bool) -> Self {
        Self((self.0 & !0x00004000u32) | ((v as u32) << 14))
    }
    #[inline]
    pub const fn enable_cdef(self) -> bool {
        (self.0 & 0x00004000u32) != 0
    }
    #[inline]
    pub const fn with_enable_restoration(self, v: bool) -> Self {
        Self((self.0 & !0x00008000u32) | ((v as u32) << 15))
    }
    #[inline]
    pub const fn enable_restoration(self) -> bool {
        (self.0 & 0x00008000u32) != 0
    }
    #[inline]
    pub const fn with_film_grain_params_present(self, v: bool) -> Self {
        Self((self.0 & !0x00010000u32) | ((v as u32) << 16))
    }
    #[inline]
    pub const fn film_grain_params_present(self) -> bool {
        (self.0 & 0x00010000u32) != 0
    }
    #[inline]
    pub const fn with_timing_info_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00020000u32) | ((v as u32) << 17))
    }
    #[inline]
    pub const fn timing_info_present_flag(self) -> bool {
        (self.0 & 0x00020000u32) != 0
    }
    #[inline]
    pub const fn with_initial_display_delay_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00040000u32) | ((v as u32) << 18))
    }
    #[inline]
    pub const fn initial_display_delay_present_flag(self) -> bool {
        (self.0 & 0x00040000u32) != 0
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoAV1SequenceHeaderFlags>() == 4);
    assert!(::core::mem::align_of::<StdVideoAV1SequenceHeaderFlags>() == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoAV1SequenceHeader {
    pub flags: StdVideoAV1SequenceHeaderFlags,
    pub seq_profile: StdVideoAV1Profile,
    pub frame_width_bits_minus_1: u8,
    pub frame_height_bits_minus_1: u8,
    pub max_frame_width_minus_1: u16,
    pub max_frame_height_minus_1: u16,
    pub delta_frame_id_length_minus_2: u8,
    pub additional_frame_id_length_minus_1: u8,
    pub order_hint_bits_minus_1: u8,
    pub seq_force_integer_mv: u8,
    pub seq_force_screen_content_tools: u8,
    pub reserved1: [u8; 5],
    pub pColorConfig: *const StdVideoAV1ColorConfig,
    pub pTimingInfo: *const StdVideoAV1TimingInfo,
}
impl Default for StdVideoAV1SequenceHeader {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoAV1SequenceHeader>() == 40);
    assert!(::core::mem::align_of::<StdVideoAV1SequenceHeader>() == 8);
    assert!(::core::mem::offset_of!(StdVideoAV1SequenceHeader, flags) == 0);
    assert!(::core::mem::offset_of!(StdVideoAV1SequenceHeader, seq_profile) == 4);
    assert!(::core::mem::offset_of!(StdVideoAV1SequenceHeader, frame_width_bits_minus_1) == 8);
    assert!(::core::mem::offset_of!(StdVideoAV1SequenceHeader, frame_height_bits_minus_1) == 9);
    assert!(::core::mem::offset_of!(StdVideoAV1SequenceHeader, max_frame_width_minus_1) == 10);
    assert!(::core::mem::offset_of!(StdVideoAV1SequenceHeader, max_frame_height_minus_1) == 12);
    assert!(::core::mem::offset_of!(StdVideoAV1SequenceHeader, delta_frame_id_length_minus_2) == 14);
    assert!(::core::mem::offset_of!(StdVideoAV1SequenceHeader, additional_frame_id_length_minus_1) == 15);
    assert!(::core::mem::offset_of!(StdVideoAV1SequenceHeader, order_hint_bits_minus_1) == 16);
    assert!(::core::mem::offset_of!(StdVideoAV1SequenceHeader, seq_force_integer_mv) == 17);
    assert!(::core::mem::offset_of!(StdVideoAV1SequenceHeader, seq_force_screen_content_tools) == 18);
    assert!(::core::mem::offset_of!(StdVideoAV1SequenceHeader, reserved1) == 19);
    assert!(::core::mem::offset_of!(StdVideoAV1SequenceHeader, pColorConfig) == 24);
    assert!(::core::mem::offset_of!(StdVideoAV1SequenceHeader, pTimingInfo) == 32);
};

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdVideoDecodeAV1PictureInfoFlags(pub u32);
impl StdVideoDecodeAV1PictureInfoFlags {
    #[inline]
    pub const fn with_error_resilient_mode(self, v: bool) -> Self {
        Self((self.0 & !0x00000001u32) | (v as u32))
    }
    #[inline]
    pub const fn error_resilient_mode(self) -> bool {
        (self.0 & 0x00000001u32) != 0
    }
    #[inline]
    pub const fn with_disable_cdf_update(self, v: bool) -> Self {
        Self((self.0 & !0x00000002u32) | ((v as u32) << 1))
    }
    #[inline]
    pub const fn disable_cdf_update(self) -> bool {
        (self.0 & 0x00000002u32) != 0
    }
    #[inline]
    pub const fn with_use_superres(self, v: bool) -> Self {
        Self((self.0 & !0x00000004u32) | ((v as u32) << 2))
    }
    #[inline]
    pub const fn use_superres(self) -> bool {
        (self.0 & 0x00000004u32) != 0
    }
    #[inline]
    pub const fn with_render_and_frame_size_different(self, v: bool) -> Self {
        Self((self.0 & !0x00000008u32) | ((v as u32) << 3))
    }
    #[inline]
    pub const fn render_and_frame_size_different(self) -> bool {
        (self.0 & 0x00000008u32) != 0
    }
    #[inline]
    pub const fn with_allow_screen_content_tools(self, v: bool) -> Self {
        Self((self.0 & !0x00000010u32) | ((v as u32) << 4))
    }
    #[inline]
    pub const fn allow_screen_content_tools(self) -> bool {
        (self.0 & 0x00000010u32) != 0
    }
    #[inline]
    pub const fn with_is_filter_switchable(self, v: bool) -> Self {
        Self((self.0 & !0x00000020u32) | ((v as u32) << 5))
    }
    #[inline]
    pub const fn is_filter_switchable(self) -> bool {
        (self.0 & 0x00000020u32) != 0
    }
    #[inline]
    pub const fn with_force_integer_mv(self, v: bool) -> Self {
        Self((self.0 & !0x00000040u32) | ((v as u32) << 6))
    }
    #[inline]
    pub const fn force_integer_mv(self) -> bool {
        (self.0 & 0x00000040u32) != 0
    }
    #[inline]
    pub const fn with_frame_size_override_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000080u32) | ((v as u32) << 7))
    }
    #[inline]
    pub const fn frame_size_override_flag(self) -> bool {
        (self.0 & 0x00000080u32) != 0
    }
    #[inline]
    pub const fn with_buffer_removal_time_present_flag(self, v: bool) -> Self {
        Self((self.0 & !0x00000100u32) | ((v as u32) << 8))
    }
    #[inline]
    pub const fn buffer_removal_time_present_flag(self) -> bool {
        (self.0 & 0x00000100u32) != 0
    }
    #[inline]
    pub const fn with_allow_intrabc(self, v: bool) -> Self {
        Self((self.0 & !0x00000200u32) | ((v as u32) << 9))
    }
    #[inline]
    pub const fn allow_intrabc(self) -> bool {
        (self.0 & 0x00000200u32) != 0
    }
    #[inline]
    pub const fn with_frame_refs_short_signaling(self, v: bool) -> Self {
        Self((self.0 & !0x00000400u32) | ((v as u32) << 10))
    }
    #[inline]
    pub const fn frame_refs_short_signaling(self) -> bool {
        (self.0 & 0x00000400u32) != 0
    }
    #[inline]
    pub const fn with_allow_high_precision_mv(self, v: bool) -> Self {
        Self((self.0 & !0x00000800u32) | ((v as u32) << 11))
    }
    #[inline]
    pub const fn allow_high_precision_mv(self) -> bool {
        (self.0 & 0x00000800u32) != 0
    }
    #[inline]
    pub const fn with_is_motion_mode_switchable(self, v: bool) -> Self {
        Self((self.0 & !0x00001000u32) | ((v as u32) << 12))
    }
    #[inline]
    pub const fn is_motion_mode_switchable(self) -> bool {
        (self.0 & 0x00001000u32) != 0
    }
    #[inline]
    pub const fn with_use_ref_frame_mvs(self, v: bool) -> Self {
        Self((self.0 & !0x00002000u32) | ((v as u32) << 13))
    }
    #[inline]
    pub const fn use_ref_frame_mvs(self) -> bool {
        (self.0 & 0x00002000u32) != 0
    }
    #[inline]
    pub const fn with_disable_frame_end_update_cdf(self, v: bool) -> Self {
        Self((self.0 & !0x00004000u32) | ((v as u32) << 14))
    }
    #[inline]
    pub const fn disable_frame_end_update_cdf(self) -> bool {
        (self.0 & 0x00004000u32) != 0
    }
    #[inline]
    pub const fn with_allow_warped_motion(self, v: bool) -> Self {
        Self((self.0 & !0x00008000u32) | ((v as u32) << 15))
    }
    #[inline]
    pub const fn allow_warped_motion(self) -> bool {
        (self.0 & 0x00008000u32) != 0
    }
    #[inline]
    pub const fn with_reduced_tx_set(self, v: bool) -> Self {
        Self((self.0 & !0x00010000u32) | ((v as u32) << 16))
    }
    #[inline]
    pub const fn reduced_tx_set(self) -> bool {
        (self.0 & 0x00010000u32) != 0
    }
    #[inline]
    pub const fn with_reference_select(self, v: bool) -> Self {
        Self((self.0 & !0x00020000u32) | ((v as u32) << 17))
    }
    #[inline]
    pub const fn reference_select(self) -> bool {
        (self.0 & 0x00020000u32) != 0
    }
    #[inline]
    pub const fn with_skip_mode_present(self, v: bool) -> Self {
        Self((self.0 & !0x00040000u32) | ((v as u32) << 18))
    }
    #[inline]
    pub const fn skip_mode_present(self) -> bool {
        (self.0 & 0x00040000u32) != 0
    }
    #[inline]
    pub const fn with_delta_q_present(self, v: bool) -> Self {
        Self((self.0 & !0x00080000u32) | ((v as u32) << 19))
    }
    #[inline]
    pub const fn delta_q_present(self) -> bool {
        (self.0 & 0x00080000u32) != 0
    }
    #[inline]
    pub const fn with_delta_lf_present(self, v: bool) -> Self {
        Self((self.0 & !0x00100000u32) | ((v as u32) << 20))
    }
    #[inline]
    pub const fn delta_lf_present(self) -> bool {
        (self.0 & 0x00100000u32) != 0
    }
    #[inline]
    pub const fn with_delta_lf_multi(self, v: bool) -> Self {
        Self((self.0 & !0x00200000u32) | ((v as u32) << 21))
    }
    #[inline]
    pub const fn delta_lf_multi(self) -> bool {
        (self.0 & 0x00200000u32) != 0
    }
    #[inline]
    pub const fn with_segmentation_enabled(self, v: bool) -> Self {
        Self((self.0 & !0x00400000u32) | ((v as u32) << 22))
    }
    #[inline]
    pub const fn segmentation_enabled(self) -> bool {
        (self.0 & 0x00400000u32) != 0
    }
    #[inline]
    pub const fn with_segmentation_update_map(self, v: bool) -> Self {
        Self((self.0 & !0x00800000u32) | ((v as u32) << 23))
    }
    #[inline]
    pub const fn segmentation_update_map(self) -> bool {
        (self.0 & 0x00800000u32) != 0
    }
    #[inline]
    pub const fn with_segmentation_temporal_update(self, v: bool) -> Self {
        Self((self.0 & !0x01000000u32) | ((v as u32) << 24))
    }
    #[inline]
    pub const fn segmentation_temporal_update(self) -> bool {
        (self.0 & 0x01000000u32) != 0
    }
    #[inline]
    pub const fn with_segmentation_update_data(self, v: bool) -> Self {
        Self((self.0 & !0x02000000u32) | ((v as u32) << 25))
    }
    #[inline]
    pub const fn segmentation_update_data(self) -> bool {
        (self.0 & 0x02000000u32) != 0
    }
    #[inline]
    pub const fn with_UsesLr(self, v: bool) -> Self {
        Self((self.0 & !0x04000000u32) | ((v as u32) << 26))
    }
    #[inline]
    pub const fn UsesLr(self) -> bool {
        (self.0 & 0x04000000u32) != 0
    }
    #[inline]
    pub const fn with_usesChromaLr(self, v: bool) -> Self {
        Self((self.0 & !0x08000000u32) | ((v as u32) << 27))
    }
    #[inline]
    pub const fn usesChromaLr(self) -> bool {
        (self.0 & 0x08000000u32) != 0
    }
    #[inline]
    pub const fn with_apply_grain(self, v: bool) -> Self {
        Self((self.0 & !0x10000000u32) | ((v as u32) << 28))
    }
    #[inline]
    pub const fn apply_grain(self) -> bool {
        (self.0 & 0x10000000u32) != 0
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoDecodeAV1PictureInfoFlags>() == 4);
    assert!(::core::mem::align_of::<StdVideoDecodeAV1PictureInfoFlags>() == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoDecodeAV1PictureInfo {
    pub flags: StdVideoDecodeAV1PictureInfoFlags,
    pub frame_type: StdVideoAV1FrameType,
    pub current_frame_id: u32,
    pub OrderHint: u8,
    pub primary_ref_frame: u8,
    pub refresh_frame_flags: u8,
    pub reserved1: u8,
    pub interpolation_filter: StdVideoAV1InterpolationFilter,
    pub TxMode: StdVideoAV1TxMode,
    pub delta_q_res: u8,
    pub delta_lf_res: u8,
    pub SkipModeFrame: [u8; STD_VIDEO_AV1_SKIP_MODE_FRAMES],
    pub coded_denom: u8,
    pub reserved2: [u8; 3],
    pub OrderHints: [u8; STD_VIDEO_AV1_NUM_REF_FRAMES],
    pub expectedFrameId: [u32; STD_VIDEO_AV1_NUM_REF_FRAMES],
    pub pTileInfo: *const StdVideoAV1TileInfo,
    pub pQuantization: *const StdVideoAV1Quantization,
    pub pSegmentation: *const StdVideoAV1Segmentation,
    pub pLoopFilter: *const StdVideoAV1LoopFilter,
    pub pCDEF: *const StdVideoAV1CDEF,
    pub pLoopRestoration: *const StdVideoAV1LoopRestoration,
    pub pGlobalMotion: *const StdVideoAV1GlobalMotion,
    pub pFilmGrain: *const StdVideoAV1FilmGrain,
}
impl Default for StdVideoDecodeAV1PictureInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoDecodeAV1PictureInfo>() == 136);
    assert!(::core::mem::align_of::<StdVideoDecodeAV1PictureInfo>() == 8);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1PictureInfo, flags) == 0);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1PictureInfo, frame_type) == 4);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1PictureInfo, current_frame_id) == 8);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1PictureInfo, OrderHint) == 12);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1PictureInfo, primary_ref_frame) == 13);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1PictureInfo, refresh_frame_flags) == 14);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1PictureInfo, reserved1) == 15);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1PictureInfo, interpolation_filter) == 16);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1PictureInfo, TxMode) == 20);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1PictureInfo, delta_q_res) == 24);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1PictureInfo, delta_lf_res) == 25);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1PictureInfo, SkipModeFrame) == 26);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1PictureInfo, coded_denom) == 28);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1PictureInfo, reserved2) == 29);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1PictureInfo, OrderHints) == 32);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1PictureInfo, expectedFrameId) == 40);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1PictureInfo, pTileInfo) == 72);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1PictureInfo, pQuantization) == 80);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1PictureInfo, pSegmentation) == 88);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1PictureInfo, pLoopFilter) == 96);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1PictureInfo, pCDEF) == 104);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1PictureInfo, pLoopRestoration) == 112);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1PictureInfo, pGlobalMotion) == 120);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1PictureInfo, pFilmGrain) == 128);
};

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdVideoDecodeAV1ReferenceInfoFlags(pub u32);
impl StdVideoDecodeAV1ReferenceInfoFlags {
    #[inline]
    pub const fn with_disable_frame_end_update_cdf(self, v: bool) -> Self {
        Self((self.0 & !0x00000001u32) | (v as u32))
    }
    #[inline]
    pub const fn disable_frame_end_update_cdf(self) -> bool {
        (self.0 & 0x00000001u32) != 0
    }
    #[inline]
    pub const fn with_segmentation_enabled(self, v: bool) -> Self {
        Self((self.0 & !0x00000002u32) | ((v as u32) << 1))
    }
    #[inline]
    pub const fn segmentation_enabled(self) -> bool {
        (self.0 & 0x00000002u32) != 0
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoDecodeAV1ReferenceInfoFlags>() == 4);
    assert!(::core::mem::align_of::<StdVideoDecodeAV1ReferenceInfoFlags>() == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoDecodeAV1ReferenceInfo {
    pub flags: StdVideoDecodeAV1ReferenceInfoFlags,
    pub frame_type: u8,
    pub RefFrameSignBias: u8,
    pub OrderHint: u8,
    pub SavedOrderHints: [u8; STD_VIDEO_AV1_NUM_REF_FRAMES],
}
impl Default for StdVideoDecodeAV1ReferenceInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoDecodeAV1ReferenceInfo>() == 16);
    assert!(::core::mem::align_of::<StdVideoDecodeAV1ReferenceInfo>() == 4);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1ReferenceInfo, flags) == 0);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1ReferenceInfo, frame_type) == 4);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1ReferenceInfo, RefFrameSignBias) == 5);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1ReferenceInfo, OrderHint) == 6);
    assert!(::core::mem::offset_of!(StdVideoDecodeAV1ReferenceInfo, SavedOrderHints) == 7);
};

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdVideoVP9ColorConfigFlags(pub u32);
impl StdVideoVP9ColorConfigFlags {
    #[inline]
    pub const fn with_color_range(self, v: bool) -> Self {
        Self((self.0 & !0x00000001u32) | (v as u32))
    }
    #[inline]
    pub const fn color_range(self) -> bool {
        (self.0 & 0x00000001u32) != 0
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoVP9ColorConfigFlags>() == 4);
    assert!(::core::mem::align_of::<StdVideoVP9ColorConfigFlags>() == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoVP9ColorConfig {
    pub flags: StdVideoVP9ColorConfigFlags,
    pub BitDepth: u8,
    pub subsampling_x: u8,
    pub subsampling_y: u8,
    pub reserved1: u8,
    pub color_space: StdVideoVP9ColorSpace,
}
impl Default for StdVideoVP9ColorConfig {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoVP9ColorConfig>() == 12);
    assert!(::core::mem::align_of::<StdVideoVP9ColorConfig>() == 4);
    assert!(::core::mem::offset_of!(StdVideoVP9ColorConfig, flags) == 0);
    assert!(::core::mem::offset_of!(StdVideoVP9ColorConfig, BitDepth) == 4);
    assert!(::core::mem::offset_of!(StdVideoVP9ColorConfig, subsampling_x) == 5);
    assert!(::core::mem::offset_of!(StdVideoVP9ColorConfig, subsampling_y) == 6);
    assert!(::core::mem::offset_of!(StdVideoVP9ColorConfig, reserved1) == 7);
    assert!(::core::mem::offset_of!(StdVideoVP9ColorConfig, color_space) == 8);
};

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdVideoVP9LoopFilterFlags(pub u32);
impl StdVideoVP9LoopFilterFlags {
    #[inline]
    pub const fn with_loop_filter_delta_enabled(self, v: bool) -> Self {
        Self((self.0 & !0x00000001u32) | (v as u32))
    }
    #[inline]
    pub const fn loop_filter_delta_enabled(self) -> bool {
        (self.0 & 0x00000001u32) != 0
    }
    #[inline]
    pub const fn with_loop_filter_delta_update(self, v: bool) -> Self {
        Self((self.0 & !0x00000002u32) | ((v as u32) << 1))
    }
    #[inline]
    pub const fn loop_filter_delta_update(self) -> bool {
        (self.0 & 0x00000002u32) != 0
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoVP9LoopFilterFlags>() == 4);
    assert!(::core::mem::align_of::<StdVideoVP9LoopFilterFlags>() == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoVP9LoopFilter {
    pub flags: StdVideoVP9LoopFilterFlags,
    pub loop_filter_level: u8,
    pub loop_filter_sharpness: u8,
    pub update_ref_delta: u8,
    pub loop_filter_ref_deltas: [i8; STD_VIDEO_VP9_MAX_REF_FRAMES],
    pub update_mode_delta: u8,
    pub loop_filter_mode_deltas: [i8; STD_VIDEO_VP9_LOOP_FILTER_ADJUSTMENTS],
}
impl Default for StdVideoVP9LoopFilter {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoVP9LoopFilter>() == 16);
    assert!(::core::mem::align_of::<StdVideoVP9LoopFilter>() == 4);
    assert!(::core::mem::offset_of!(StdVideoVP9LoopFilter, flags) == 0);
    assert!(::core::mem::offset_of!(StdVideoVP9LoopFilter, loop_filter_level) == 4);
    assert!(::core::mem::offset_of!(StdVideoVP9LoopFilter, loop_filter_sharpness) == 5);
    assert!(::core::mem::offset_of!(StdVideoVP9LoopFilter, update_ref_delta) == 6);
    assert!(::core::mem::offset_of!(StdVideoVP9LoopFilter, loop_filter_ref_deltas) == 7);
    assert!(::core::mem::offset_of!(StdVideoVP9LoopFilter, update_mode_delta) == 11);
    assert!(::core::mem::offset_of!(StdVideoVP9LoopFilter, loop_filter_mode_deltas) == 12);
};

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdVideoVP9SegmentationFlags(pub u32);
impl StdVideoVP9SegmentationFlags {
    #[inline]
    pub const fn with_segmentation_update_map(self, v: bool) -> Self {
        Self((self.0 & !0x00000001u32) | (v as u32))
    }
    #[inline]
    pub const fn segmentation_update_map(self) -> bool {
        (self.0 & 0x00000001u32) != 0
    }
    #[inline]
    pub const fn with_segmentation_temporal_update(self, v: bool) -> Self {
        Self((self.0 & !0x00000002u32) | ((v as u32) << 1))
    }
    #[inline]
    pub const fn segmentation_temporal_update(self) -> bool {
        (self.0 & 0x00000002u32) != 0
    }
    #[inline]
    pub const fn with_segmentation_update_data(self, v: bool) -> Self {
        Self((self.0 & !0x00000004u32) | ((v as u32) << 2))
    }
    #[inline]
    pub const fn segmentation_update_data(self) -> bool {
        (self.0 & 0x00000004u32) != 0
    }
    #[inline]
    pub const fn with_segmentation_abs_or_delta_update(self, v: bool) -> Self {
        Self((self.0 & !0x00000008u32) | ((v as u32) << 3))
    }
    #[inline]
    pub const fn segmentation_abs_or_delta_update(self) -> bool {
        (self.0 & 0x00000008u32) != 0
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoVP9SegmentationFlags>() == 4);
    assert!(::core::mem::align_of::<StdVideoVP9SegmentationFlags>() == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoVP9Segmentation {
    pub flags: StdVideoVP9SegmentationFlags,
    pub segmentation_tree_probs: [u8; STD_VIDEO_VP9_MAX_SEGMENTATION_TREE_PROBS],
    pub segmentation_pred_prob: [u8; STD_VIDEO_VP9_MAX_SEGMENTATION_PRED_PROB],
    pub FeatureEnabled: [u8; STD_VIDEO_VP9_MAX_SEGMENTS],
    pub FeatureData: [[i16; STD_VIDEO_VP9_SEG_LVL_MAX]; STD_VIDEO_VP9_MAX_SEGMENTS],
}
impl Default for StdVideoVP9Segmentation {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoVP9Segmentation>() == 88);
    assert!(::core::mem::align_of::<StdVideoVP9Segmentation>() == 4);
    assert!(::core::mem::offset_of!(StdVideoVP9Segmentation, flags) == 0);
    assert!(::core::mem::offset_of!(StdVideoVP9Segmentation, segmentation_tree_probs) == 4);
    assert!(::core::mem::offset_of!(StdVideoVP9Segmentation, segmentation_pred_prob) == 11);
    assert!(::core::mem::offset_of!(StdVideoVP9Segmentation, FeatureEnabled) == 14);
    assert!(::core::mem::offset_of!(StdVideoVP9Segmentation, FeatureData) == 22);
};

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StdVideoDecodeVP9PictureInfoFlags(pub u32);
impl StdVideoDecodeVP9PictureInfoFlags {
    #[inline]
    pub const fn with_error_resilient_mode(self, v: bool) -> Self {
        Self((self.0 & !0x00000001u32) | (v as u32))
    }
    #[inline]
    pub const fn error_resilient_mode(self) -> bool {
        (self.0 & 0x00000001u32) != 0
    }
    #[inline]
    pub const fn with_intra_only(self, v: bool) -> Self {
        Self((self.0 & !0x00000002u32) | ((v as u32) << 1))
    }
    #[inline]
    pub const fn intra_only(self) -> bool {
        (self.0 & 0x00000002u32) != 0
    }
    #[inline]
    pub const fn with_allow_high_precision_mv(self, v: bool) -> Self {
        Self((self.0 & !0x00000004u32) | ((v as u32) << 2))
    }
    #[inline]
    pub const fn allow_high_precision_mv(self) -> bool {
        (self.0 & 0x00000004u32) != 0
    }
    #[inline]
    pub const fn with_refresh_frame_context(self, v: bool) -> Self {
        Self((self.0 & !0x00000008u32) | ((v as u32) << 3))
    }
    #[inline]
    pub const fn refresh_frame_context(self) -> bool {
        (self.0 & 0x00000008u32) != 0
    }
    #[inline]
    pub const fn with_frame_parallel_decoding_mode(self, v: bool) -> Self {
        Self((self.0 & !0x00000010u32) | ((v as u32) << 4))
    }
    #[inline]
    pub const fn frame_parallel_decoding_mode(self) -> bool {
        (self.0 & 0x00000010u32) != 0
    }
    #[inline]
    pub const fn with_segmentation_enabled(self, v: bool) -> Self {
        Self((self.0 & !0x00000020u32) | ((v as u32) << 5))
    }
    #[inline]
    pub const fn segmentation_enabled(self) -> bool {
        (self.0 & 0x00000020u32) != 0
    }
    #[inline]
    pub const fn with_show_frame(self, v: bool) -> Self {
        Self((self.0 & !0x00000040u32) | ((v as u32) << 6))
    }
    #[inline]
    pub const fn show_frame(self) -> bool {
        (self.0 & 0x00000040u32) != 0
    }
    #[inline]
    pub const fn with_UsePrevFrameMvs(self, v: bool) -> Self {
        Self((self.0 & !0x00000080u32) | ((v as u32) << 7))
    }
    #[inline]
    pub const fn UsePrevFrameMvs(self) -> bool {
        (self.0 & 0x00000080u32) != 0
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoDecodeVP9PictureInfoFlags>() == 4);
    assert!(::core::mem::align_of::<StdVideoDecodeVP9PictureInfoFlags>() == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StdVideoDecodeVP9PictureInfo {
    pub flags: StdVideoDecodeVP9PictureInfoFlags,
    pub profile: StdVideoVP9Profile,
    pub frame_type: StdVideoVP9FrameType,
    pub frame_context_idx: u8,
    pub reset_frame_context: u8,
    pub refresh_frame_flags: u8,
    pub ref_frame_sign_bias_mask: u8,
    pub interpolation_filter: StdVideoVP9InterpolationFilter,
    pub base_q_idx: u8,
    pub delta_q_y_dc: i8,
    pub delta_q_uv_dc: i8,
    pub delta_q_uv_ac: i8,
    pub tile_cols_log2: u8,
    pub tile_rows_log2: u8,
    pub reserved1: [u16; 3],
    pub pColorConfig: *const StdVideoVP9ColorConfig,
    pub pLoopFilter: *const StdVideoVP9LoopFilter,
    pub pSegmentation: *const StdVideoVP9Segmentation,
}
impl Default for StdVideoDecodeVP9PictureInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<StdVideoDecodeVP9PictureInfo>() == 56);
    assert!(::core::mem::align_of::<StdVideoDecodeVP9PictureInfo>() == 8);
    assert!(::core::mem::offset_of!(StdVideoDecodeVP9PictureInfo, flags) == 0);
    assert!(::core::mem::offset_of!(StdVideoDecodeVP9PictureInfo, profile) == 4);
    assert!(::core::mem::offset_of!(StdVideoDecodeVP9PictureInfo, frame_type) == 8);
    assert!(::core::mem::offset_of!(StdVideoDecodeVP9PictureInfo, frame_context_idx) == 12);
    assert!(::core::mem::offset_of!(StdVideoDecodeVP9PictureInfo, reset_frame_context) == 13);
    assert!(::core::mem::offset_of!(StdVideoDecodeVP9PictureInfo, refresh_frame_flags) == 14);
    assert!(::core::mem::offset_of!(StdVideoDecodeVP9PictureInfo, ref_frame_sign_bias_mask) == 15);
    assert!(::core::mem::offset_of!(StdVideoDecodeVP9PictureInfo, interpolation_filter) == 16);
    assert!(::core::mem::offset_of!(StdVideoDecodeVP9PictureInfo, base_q_idx) == 20);
    assert!(::core::mem::offset_of!(StdVideoDecodeVP9PictureInfo, delta_q_y_dc) == 21);
    assert!(::core::mem::offset_of!(StdVideoDecodeVP9PictureInfo, delta_q_uv_dc) == 22);
    assert!(::core::mem::offset_of!(StdVideoDecodeVP9PictureInfo, delta_q_uv_ac) == 23);
    assert!(::core::mem::offset_of!(StdVideoDecodeVP9PictureInfo, tile_cols_log2) == 24);
    assert!(::core::mem::offset_of!(StdVideoDecodeVP9PictureInfo, tile_rows_log2) == 25);
    assert!(::core::mem::offset_of!(StdVideoDecodeVP9PictureInfo, reserved1) == 26);
    assert!(::core::mem::offset_of!(StdVideoDecodeVP9PictureInfo, pColorConfig) == 32);
    assert!(::core::mem::offset_of!(StdVideoDecodeVP9PictureInfo, pLoopFilter) == 40);
    assert!(::core::mem::offset_of!(StdVideoDecodeVP9PictureInfo, pSegmentation) == 48);
};

// Vulkan KHR per-codec decode structs
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoDecodeH264ProfileInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub std_profile_idc: StdVideoH264ProfileIdc,
    pub picture_layout: i32,
}
impl Default for VkVideoDecodeH264ProfileInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_DECODE_H264_PROFILE_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoDecodeH264ProfileInfoKHR>() == 24);
    assert!(::core::mem::align_of::<VkVideoDecodeH264ProfileInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264ProfileInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264ProfileInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264ProfileInfoKHR, std_profile_idc) == 16);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264ProfileInfoKHR, picture_layout) == 20);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoDecodeH264CapabilitiesKHR {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub max_level_idc: StdVideoH264LevelIdc,
    pub field_offset_granularity: VkOffset2D,
}
impl Default for VkVideoDecodeH264CapabilitiesKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_DECODE_H264_CAPABILITIES_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoDecodeH264CapabilitiesKHR>() == 32);
    assert!(::core::mem::align_of::<VkVideoDecodeH264CapabilitiesKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264CapabilitiesKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264CapabilitiesKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264CapabilitiesKHR, max_level_idc) == 16);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264CapabilitiesKHR, field_offset_granularity) == 20);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoDecodeH264SessionParametersAddInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub std_sps_count: u32,
    pub p_std_sps_s: *const StdVideoH264SequenceParameterSet,
    pub std_pps_count: u32,
    pub p_std_pps_s: *const StdVideoH264PictureParameterSet,
}
impl Default for VkVideoDecodeH264SessionParametersAddInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_DECODE_H264_SESSION_PARAMETERS_ADD_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoDecodeH264SessionParametersAddInfoKHR>() == 48);
    assert!(::core::mem::align_of::<VkVideoDecodeH264SessionParametersAddInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264SessionParametersAddInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264SessionParametersAddInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264SessionParametersAddInfoKHR, std_sps_count) == 16);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264SessionParametersAddInfoKHR, p_std_sps_s) == 24);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264SessionParametersAddInfoKHR, std_pps_count) == 32);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264SessionParametersAddInfoKHR, p_std_pps_s) == 40);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoDecodeH264SessionParametersCreateInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub max_std_sps_count: u32,
    pub max_std_pps_count: u32,
    pub p_parameters_add_info: *const VkVideoDecodeH264SessionParametersAddInfoKHR,
}
impl Default for VkVideoDecodeH264SessionParametersCreateInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_DECODE_H264_SESSION_PARAMETERS_CREATE_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoDecodeH264SessionParametersCreateInfoKHR>() == 32);
    assert!(::core::mem::align_of::<VkVideoDecodeH264SessionParametersCreateInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264SessionParametersCreateInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264SessionParametersCreateInfoKHR, p_next) == 8);
    assert!(
        ::core::mem::offset_of!(VkVideoDecodeH264SessionParametersCreateInfoKHR, max_std_sps_count) == 16
    );
    assert!(
        ::core::mem::offset_of!(VkVideoDecodeH264SessionParametersCreateInfoKHR, max_std_pps_count) == 20
    );
    assert!(
        ::core::mem::offset_of!(VkVideoDecodeH264SessionParametersCreateInfoKHR, p_parameters_add_info) == 24
    );
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoDecodeH264PictureInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub p_std_picture_info: *const StdVideoDecodeH264PictureInfo,
    pub slice_count: u32,
    pub p_slice_offsets: *const u32,
}
impl Default for VkVideoDecodeH264PictureInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_DECODE_H264_PICTURE_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoDecodeH264PictureInfoKHR>() == 40);
    assert!(::core::mem::align_of::<VkVideoDecodeH264PictureInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264PictureInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264PictureInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264PictureInfoKHR, p_std_picture_info) == 16);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264PictureInfoKHR, slice_count) == 24);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264PictureInfoKHR, p_slice_offsets) == 32);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoDecodeH264DpbSlotInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub p_std_reference_info: *const StdVideoDecodeH264ReferenceInfo,
}
impl Default for VkVideoDecodeH264DpbSlotInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_DECODE_H264_DPB_SLOT_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoDecodeH264DpbSlotInfoKHR>() == 24);
    assert!(::core::mem::align_of::<VkVideoDecodeH264DpbSlotInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264DpbSlotInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264DpbSlotInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264DpbSlotInfoKHR, p_std_reference_info) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoDecodeH264InlineSessionParametersInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub p_std_sps: *const StdVideoH264SequenceParameterSet,
    pub p_std_pps: *const StdVideoH264PictureParameterSet,
}
impl Default for VkVideoDecodeH264InlineSessionParametersInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_DECODE_H264_INLINE_SESSION_PARAMETERS_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoDecodeH264InlineSessionParametersInfoKHR>() == 32);
    assert!(::core::mem::align_of::<VkVideoDecodeH264InlineSessionParametersInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264InlineSessionParametersInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264InlineSessionParametersInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264InlineSessionParametersInfoKHR, p_std_sps) == 16);
    assert!(::core::mem::offset_of!(VkVideoDecodeH264InlineSessionParametersInfoKHR, p_std_pps) == 24);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoDecodeH265ProfileInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub std_profile_idc: StdVideoH265ProfileIdc,
}
impl Default for VkVideoDecodeH265ProfileInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_DECODE_H265_PROFILE_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoDecodeH265ProfileInfoKHR>() == 24);
    assert!(::core::mem::align_of::<VkVideoDecodeH265ProfileInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265ProfileInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265ProfileInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265ProfileInfoKHR, std_profile_idc) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoDecodeH265CapabilitiesKHR {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub max_level_idc: StdVideoH265LevelIdc,
}
impl Default for VkVideoDecodeH265CapabilitiesKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_DECODE_H265_CAPABILITIES_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoDecodeH265CapabilitiesKHR>() == 24);
    assert!(::core::mem::align_of::<VkVideoDecodeH265CapabilitiesKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265CapabilitiesKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265CapabilitiesKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265CapabilitiesKHR, max_level_idc) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoDecodeH265SessionParametersAddInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub std_vps_count: u32,
    pub p_std_vps_s: *const StdVideoH265VideoParameterSet,
    pub std_sps_count: u32,
    pub p_std_sps_s: *const StdVideoH265SequenceParameterSet,
    pub std_pps_count: u32,
    pub p_std_pps_s: *const StdVideoH265PictureParameterSet,
}
impl Default for VkVideoDecodeH265SessionParametersAddInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_DECODE_H265_SESSION_PARAMETERS_ADD_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoDecodeH265SessionParametersAddInfoKHR>() == 64);
    assert!(::core::mem::align_of::<VkVideoDecodeH265SessionParametersAddInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265SessionParametersAddInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265SessionParametersAddInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265SessionParametersAddInfoKHR, std_vps_count) == 16);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265SessionParametersAddInfoKHR, p_std_vps_s) == 24);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265SessionParametersAddInfoKHR, std_sps_count) == 32);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265SessionParametersAddInfoKHR, p_std_sps_s) == 40);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265SessionParametersAddInfoKHR, std_pps_count) == 48);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265SessionParametersAddInfoKHR, p_std_pps_s) == 56);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoDecodeH265SessionParametersCreateInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub max_std_vps_count: u32,
    pub max_std_sps_count: u32,
    pub max_std_pps_count: u32,
    pub p_parameters_add_info: *const VkVideoDecodeH265SessionParametersAddInfoKHR,
}
impl Default for VkVideoDecodeH265SessionParametersCreateInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_DECODE_H265_SESSION_PARAMETERS_CREATE_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoDecodeH265SessionParametersCreateInfoKHR>() == 40);
    assert!(::core::mem::align_of::<VkVideoDecodeH265SessionParametersCreateInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265SessionParametersCreateInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265SessionParametersCreateInfoKHR, p_next) == 8);
    assert!(
        ::core::mem::offset_of!(VkVideoDecodeH265SessionParametersCreateInfoKHR, max_std_vps_count) == 16
    );
    assert!(
        ::core::mem::offset_of!(VkVideoDecodeH265SessionParametersCreateInfoKHR, max_std_sps_count) == 20
    );
    assert!(
        ::core::mem::offset_of!(VkVideoDecodeH265SessionParametersCreateInfoKHR, max_std_pps_count) == 24
    );
    assert!(
        ::core::mem::offset_of!(VkVideoDecodeH265SessionParametersCreateInfoKHR, p_parameters_add_info) == 32
    );
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoDecodeH265PictureInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub p_std_picture_info: *const StdVideoDecodeH265PictureInfo,
    pub slice_segment_count: u32,
    pub p_slice_segment_offsets: *const u32,
}
impl Default for VkVideoDecodeH265PictureInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_DECODE_H265_PICTURE_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoDecodeH265PictureInfoKHR>() == 40);
    assert!(::core::mem::align_of::<VkVideoDecodeH265PictureInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265PictureInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265PictureInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265PictureInfoKHR, p_std_picture_info) == 16);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265PictureInfoKHR, slice_segment_count) == 24);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265PictureInfoKHR, p_slice_segment_offsets) == 32);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoDecodeH265DpbSlotInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub p_std_reference_info: *const StdVideoDecodeH265ReferenceInfo,
}
impl Default for VkVideoDecodeH265DpbSlotInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_DECODE_H265_DPB_SLOT_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoDecodeH265DpbSlotInfoKHR>() == 24);
    assert!(::core::mem::align_of::<VkVideoDecodeH265DpbSlotInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265DpbSlotInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265DpbSlotInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265DpbSlotInfoKHR, p_std_reference_info) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoDecodeH265InlineSessionParametersInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub p_std_vps: *const StdVideoH265VideoParameterSet,
    pub p_std_sps: *const StdVideoH265SequenceParameterSet,
    pub p_std_pps: *const StdVideoH265PictureParameterSet,
}
impl Default for VkVideoDecodeH265InlineSessionParametersInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_DECODE_H265_INLINE_SESSION_PARAMETERS_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoDecodeH265InlineSessionParametersInfoKHR>() == 40);
    assert!(::core::mem::align_of::<VkVideoDecodeH265InlineSessionParametersInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265InlineSessionParametersInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265InlineSessionParametersInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265InlineSessionParametersInfoKHR, p_std_vps) == 16);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265InlineSessionParametersInfoKHR, p_std_sps) == 24);
    assert!(::core::mem::offset_of!(VkVideoDecodeH265InlineSessionParametersInfoKHR, p_std_pps) == 32);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoDecodeAV1ProfileInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub std_profile: StdVideoAV1Profile,
    pub film_grain_support: VkBool32,
}
impl Default for VkVideoDecodeAV1ProfileInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_DECODE_AV1_PROFILE_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoDecodeAV1ProfileInfoKHR>() == 24);
    assert!(::core::mem::align_of::<VkVideoDecodeAV1ProfileInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeAV1ProfileInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoDecodeAV1ProfileInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeAV1ProfileInfoKHR, std_profile) == 16);
    assert!(::core::mem::offset_of!(VkVideoDecodeAV1ProfileInfoKHR, film_grain_support) == 20);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoDecodeAV1CapabilitiesKHR {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub max_level: StdVideoAV1Level,
}
impl Default for VkVideoDecodeAV1CapabilitiesKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_DECODE_AV1_CAPABILITIES_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoDecodeAV1CapabilitiesKHR>() == 24);
    assert!(::core::mem::align_of::<VkVideoDecodeAV1CapabilitiesKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeAV1CapabilitiesKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoDecodeAV1CapabilitiesKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeAV1CapabilitiesKHR, max_level) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoDecodeAV1SessionParametersCreateInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub p_std_sequence_header: *const StdVideoAV1SequenceHeader,
}
impl Default for VkVideoDecodeAV1SessionParametersCreateInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_DECODE_AV1_SESSION_PARAMETERS_CREATE_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoDecodeAV1SessionParametersCreateInfoKHR>() == 24);
    assert!(::core::mem::align_of::<VkVideoDecodeAV1SessionParametersCreateInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeAV1SessionParametersCreateInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoDecodeAV1SessionParametersCreateInfoKHR, p_next) == 8);
    assert!(
        ::core::mem::offset_of!(VkVideoDecodeAV1SessionParametersCreateInfoKHR, p_std_sequence_header) == 16
    );
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoDecodeAV1PictureInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub p_std_picture_info: *const StdVideoDecodeAV1PictureInfo,
    pub reference_name_slot_indices: [i32; VK_MAX_VIDEO_AV1_REFERENCES_PER_FRAME_KHR],
    pub frame_header_offset: u32,
    pub tile_count: u32,
    pub p_tile_offsets: *const u32,
    pub p_tile_sizes: *const u32,
}
impl Default for VkVideoDecodeAV1PictureInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_DECODE_AV1_PICTURE_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoDecodeAV1PictureInfoKHR>() == 80);
    assert!(::core::mem::align_of::<VkVideoDecodeAV1PictureInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeAV1PictureInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoDecodeAV1PictureInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeAV1PictureInfoKHR, p_std_picture_info) == 16);
    assert!(::core::mem::offset_of!(VkVideoDecodeAV1PictureInfoKHR, reference_name_slot_indices) == 24);
    assert!(::core::mem::offset_of!(VkVideoDecodeAV1PictureInfoKHR, frame_header_offset) == 52);
    assert!(::core::mem::offset_of!(VkVideoDecodeAV1PictureInfoKHR, tile_count) == 56);
    assert!(::core::mem::offset_of!(VkVideoDecodeAV1PictureInfoKHR, p_tile_offsets) == 64);
    assert!(::core::mem::offset_of!(VkVideoDecodeAV1PictureInfoKHR, p_tile_sizes) == 72);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoDecodeAV1DpbSlotInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub p_std_reference_info: *const StdVideoDecodeAV1ReferenceInfo,
}
impl Default for VkVideoDecodeAV1DpbSlotInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_DECODE_AV1_DPB_SLOT_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoDecodeAV1DpbSlotInfoKHR>() == 24);
    assert!(::core::mem::align_of::<VkVideoDecodeAV1DpbSlotInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeAV1DpbSlotInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoDecodeAV1DpbSlotInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeAV1DpbSlotInfoKHR, p_std_reference_info) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoDecodeAV1InlineSessionParametersInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub p_std_sequence_header: *const StdVideoAV1SequenceHeader,
}
impl Default for VkVideoDecodeAV1InlineSessionParametersInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_DECODE_AV1_INLINE_SESSION_PARAMETERS_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoDecodeAV1InlineSessionParametersInfoKHR>() == 24);
    assert!(::core::mem::align_of::<VkVideoDecodeAV1InlineSessionParametersInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeAV1InlineSessionParametersInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoDecodeAV1InlineSessionParametersInfoKHR, p_next) == 8);
    assert!(
        ::core::mem::offset_of!(VkVideoDecodeAV1InlineSessionParametersInfoKHR, p_std_sequence_header) == 16
    );
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPhysicalDeviceVideoDecodeVP9FeaturesKHR {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub video_decode_vp9: VkBool32,
}
impl Default for VkPhysicalDeviceVideoDecodeVP9FeaturesKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VIDEO_DECODE_VP9_FEATURES_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkPhysicalDeviceVideoDecodeVP9FeaturesKHR>() == 24);
    assert!(::core::mem::align_of::<VkPhysicalDeviceVideoDecodeVP9FeaturesKHR>() == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceVideoDecodeVP9FeaturesKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceVideoDecodeVP9FeaturesKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceVideoDecodeVP9FeaturesKHR, video_decode_vp9) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoDecodeVP9ProfileInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub std_profile: StdVideoVP9Profile,
}
impl Default for VkVideoDecodeVP9ProfileInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_DECODE_VP9_PROFILE_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoDecodeVP9ProfileInfoKHR>() == 24);
    assert!(::core::mem::align_of::<VkVideoDecodeVP9ProfileInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeVP9ProfileInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoDecodeVP9ProfileInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeVP9ProfileInfoKHR, std_profile) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoDecodeVP9CapabilitiesKHR {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub max_level: StdVideoVP9Level,
}
impl Default for VkVideoDecodeVP9CapabilitiesKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_DECODE_VP9_CAPABILITIES_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoDecodeVP9CapabilitiesKHR>() == 24);
    assert!(::core::mem::align_of::<VkVideoDecodeVP9CapabilitiesKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeVP9CapabilitiesKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoDecodeVP9CapabilitiesKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeVP9CapabilitiesKHR, max_level) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoDecodeVP9PictureInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub p_std_picture_info: *const StdVideoDecodeVP9PictureInfo,
    pub reference_name_slot_indices: [i32; VK_MAX_VIDEO_VP9_REFERENCES_PER_FRAME_KHR],
    pub uncompressed_header_offset: u32,
    pub compressed_header_offset: u32,
    pub tiles_offset: u32,
}
impl Default for VkVideoDecodeVP9PictureInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_DECODE_VP9_PICTURE_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoDecodeVP9PictureInfoKHR>() == 48);
    assert!(::core::mem::align_of::<VkVideoDecodeVP9PictureInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeVP9PictureInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoDecodeVP9PictureInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeVP9PictureInfoKHR, p_std_picture_info) == 16);
    assert!(::core::mem::offset_of!(VkVideoDecodeVP9PictureInfoKHR, reference_name_slot_indices) == 24);
    assert!(::core::mem::offset_of!(VkVideoDecodeVP9PictureInfoKHR, uncompressed_header_offset) == 36);
    assert!(::core::mem::offset_of!(VkVideoDecodeVP9PictureInfoKHR, compressed_header_offset) == 40);
    assert!(::core::mem::offset_of!(VkVideoDecodeVP9PictureInfoKHR, tiles_offset) == 44);
};
