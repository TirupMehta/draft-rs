//! GENERATED from TinyASR's published manifest (models.json) and the Hugging Face
//! tree of TelegramMessenger/TinyASR (upstream runtime version 10, commit
//! 82df8aa2). Do not edit by hand. Every size and SHA-256 is the LFS object hash
//! of the exact compressed artifact, so an install produces those bytes or fails.
//!
//! Language packs stay gzip-compressed on disk and are decompressed in memory
//! when loaded.

use crate::models::ModelSpec;

/// One TinyASR language pack: its artifact and the language codes it serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TinyPack {
    pub spec: ModelSpec,
    /// Codes the pack recognizes, default variant first, as published.
    pub languages: &'static [&'static str],
}

/// The spoken-language identifier (tinylid): chooses the language of a clip.
pub const TINYLID: ModelSpec = ModelSpec {
    id: "tinyasr-tinylid",
    name: "TinyASR language identifier",
    quantization: "INT4",
    file_name: "tinyasr-tinylid.bin.gz",
    url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/tinylid.bin.gz",
    size: 3877996,
    sha256: "40237963d6012b31ac8a62a3efe887f0a1a1a07ed6dd99bf0b3e48b739029876",
};

/// Silero voice activity detector: finds the speech in a clip.
pub const SILERO_VAD: ModelSpec = ModelSpec {
    id: "tinyasr-silero-vad",
    name: "Silero voice activity detector",
    quantization: "F32",
    file_name: "tinyasr-silero_vad.onnx.gz",
    url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/silero_vad.onnx.gz",
    size: 1936861,
    sha256: "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13",
};

/// Every language pack, in the manifest's order.
pub const PACKS: &[TinyPack] = &[
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-en-ru-uk",
            name: "TinyASR en, ru, uk",
            quantization: "INT4",
            file_name: "tinyasr-en-ru-uk.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/en-ru-uk.tzf.gz",
            size: 33400935,
            sha256: "5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53",
        },
        languages: &["en", "ru", "uk"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-en-es-it-pt",
            name: "TinyASR es, it, pt",
            quantization: "INT4",
            file_name: "tinyasr-en-es-it-pt.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/en-es-it-pt.tzf.gz",
            size: 32201841,
            sha256: "7f2dcfcf16abd076769291aff538afa48ae08697c1ec69b90c7b9896f28b2e20",
        },
        languages: &["es", "it", "pt"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-fr-de",
            name: "TinyASR fr, de",
            quantization: "INT4",
            file_name: "tinyasr-fr-de.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/fr-de.tzf.gz",
            size: 32274593,
            sha256: "bad824503ae2250abab9004e36e863746e540209e01200a2294314e185a6b226",
        },
        languages: &["fr", "de"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-pl-cs-sk",
            name: "TinyASR pl, cs, sk",
            quantization: "INT4",
            file_name: "tinyasr-pl-cs-sk.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/pl-cs-sk.tzf.gz",
            size: 31813763,
            sha256: "66ecf9a7b787e9dc77e8b1eb56357e38f309101ea8c531825b34961f8da891fd",
        },
        languages: &["pl", "cs", "sk"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-nl-sv-no-da-is-af",
            name: "TinyASR nl, sv, no-Bokmål",
            quantization: "INT4",
            file_name: "tinyasr-nl-sv-no-da-is-af.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/nl-sv-no-da-is-af.tzf.gz",
            size: 38278216,
            sha256: "f3953e13b986071c11fc333ae6d9ca973fc0a67e9364fb5203e4ac7082e8d234",
        },
        languages: &["nl", "sv", "no-Bokmål", "no-Nynorsk", "da", "is", "af"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-ro-sq",
            name: "TinyASR ro, sq",
            quantization: "INT4",
            file_name: "tinyasr-ro-sq.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/ro-sq.tzf.gz",
            size: 36809390,
            sha256: "3ded1e7a2330cf38ebabbf1521d90f91ab6f3c32fbf01be009910fc190546d91",
        },
        languages: &["ro", "sq"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-hu-fi-et",
            name: "TinyASR hu, fi, et",
            quantization: "INT4",
            file_name: "tinyasr-hu-fi-et.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/hu-fi-et.tzf.gz",
            size: 37774766,
            sha256: "1a9748a89206e1dd0d34111d36e9c26e6ce81118da9258287601adcaaebca353",
        },
        languages: &["hu", "fi", "et"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-el",
            name: "TinyASR el",
            quantization: "INT4",
            file_name: "tinyasr-el.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/el.tzf.gz",
            size: 35845004,
            sha256: "d3f8672c1908d2bcc34c92ee33b32ea89deea0c0e94559b923d5b4a7f3cc2361",
        },
        languages: &["el"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-bg-sr-hr-bs-sl-mk",
            name: "TinyASR bg, sr, sr-Latn",
            quantization: "INT4",
            file_name: "tinyasr-bg-sr-hr-bs-sl-mk.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/bg-sr-hr-bs-sl-mk.tzf.gz",
            size: 36792910,
            sha256: "5a0818f88129b4ca15a6e5684901329a056661d9b8b8025d69ac8bb242d9d189",
        },
        languages: &["bg", "sr", "sr-Latn", "hr", "bs", "sl", "mk"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-be",
            name: "TinyASR be",
            quantization: "INT4",
            file_name: "tinyasr-be.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/be.tzf.gz",
            size: 36771925,
            sha256: "550c75a2e67f7d9a8f9a294a30d174ea3d4e6823035ce7905581f034c406f744",
        },
        languages: &["be"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-lt-lv",
            name: "TinyASR lt, lv",
            quantization: "INT4",
            file_name: "tinyasr-lt-lv.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/lt-lv.tzf.gz",
            size: 36807639,
            sha256: "908d833e27a77289c20ff114b9567e45836d33eb7b79af037df649906b7d6991",
        },
        languages: &["lt", "lv"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-hi-mr-ur",
            name: "TinyASR hi, hi-Deva, mr",
            quantization: "INT4",
            file_name: "tinyasr-hi-mr-ur.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/hi-mr-ur.tzf.gz",
            size: 31845582,
            sha256: "e3e961db0dfb0fc7508b70015280a1e7aae97d5a458840ca08b7d475e59a94ed",
        },
        languages: &["hi", "hi-Deva", "mr", "mr-Deva", "ur"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-bn",
            name: "TinyASR bn",
            quantization: "INT4",
            file_name: "tinyasr-bn.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/bn.tzf.gz",
            size: 35834382,
            sha256: "acf676cdf33b97072f83224a5af7af105f1a4d86d7e448b6a4afc5d387cba791",
        },
        languages: &["bn"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-gu-bn-pa-si-or-as",
            name: "TinyASR gu, pa, si",
            quantization: "INT4",
            file_name: "tinyasr-gu-bn-pa-si-or-as.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/gu-bn-pa-si-or-as.tzf.gz",
            size: 38290793,
            sha256: "5199fb8981ed019731d7baa1b078043607814b9c10ee76f0ef741a4583d9c83d",
        },
        languages: &["gu", "pa", "si", "or", "as"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-ta-te-kn-ml",
            name: "TinyASR ta, te, kn",
            quantization: "INT4",
            file_name: "tinyasr-ta-te-kn-ml.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/ta-te-kn-ml.tzf.gz",
            size: 38749394,
            sha256: "650a602c38c3472f0edc7aed79419fa059dc1b8887dc2e49e2333503add04853",
        },
        languages: &["ta", "te", "kn", "ml"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-zh",
            name: "TinyASR zh-Hans, zh-Hant",
            quantization: "INT4",
            file_name: "tinyasr-zh.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/zh.tzf.gz",
            size: 37248428,
            sha256: "533cd1ccf30fc6f4e0308dfa81f80f0323bacc51a927c1850a24e7a8e176bb59",
        },
        languages: &["zh-Hans", "zh-Hant"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-ja",
            name: "TinyASR ja, ja-Hira, ja-Kana",
            quantization: "INT4",
            file_name: "tinyasr-ja.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/ja.tzf.gz",
            size: 38764152,
            sha256: "a45ae9ceefd835f445129186d305162ee40a2c7603b2c8bd762e4a51cbb303d7",
        },
        languages: &["ja", "ja-Hira", "ja-Kana"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-yue",
            name: "TinyASR yue",
            quantization: "INT4",
            file_name: "tinyasr-yue.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/yue.tzf.gz",
            size: 39728127,
            sha256: "8e7cce5aed5c546930259bb7f0eb5073b72194c2a403775b5b30e00c32fec29e",
        },
        languages: &["yue"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-ko",
            name: "TinyASR ko",
            quantization: "INT4",
            file_name: "tinyasr-ko.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/ko.tzf.gz",
            size: 37771646,
            sha256: "90628502ceb88b0d06f7d47a0d01f2a2c5be7ff5df940050c8a58837396a24f0",
        },
        languages: &["ko"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-ar",
            name: "TinyASR ar, ar-EG, ar-Levantine",
            quantization: "INT4",
            file_name: "tinyasr-ar.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/ar.tzf.gz",
            size: 31288180,
            sha256: "ab77dcb6a17fd2b4b0d0ecf1534f6b1147ab28dbabcd6e5a4c4340bdd5eeb4e3",
        },
        languages: &[
            "ar",
            "ar-EG",
            "ar-Levantine",
            "ar-Gulf",
            "ar-IQ",
            "ar-MA",
            "ar-DZ",
            "ar-TN",
            "ar-LY",
            "ar-SD",
            "ar-YE",
            "ar-MR",
        ],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-fa",
            name: "TinyASR fa",
            quantization: "INT4",
            file_name: "tinyasr-fa.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/fa.tzf.gz",
            size: 35815690,
            sha256: "88dce8f9af55e337f325834222808017fe5764a35e5a8ac52375b4779808e71f",
        },
        languages: &["fa"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-am",
            name: "TinyASR am",
            quantization: "INT4",
            file_name: "tinyasr-am.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/am.tzf.gz",
            size: 36730123,
            sha256: "51a75b6df8bdc1b1d220015c5a9849499dfe63b8e1c59b7e9d4fa5777f6bb827",
        },
        languages: &["am"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-ku",
            name: "TinyASR ku-Kurmanji, ku-Sorani",
            quantization: "INT4",
            file_name: "tinyasr-ku.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/ku.tzf.gz",
            size: 36787158,
            sha256: "142e1985f19571e75761fecd7d40d27d67f6c21090e4245cdebbb28205b08ae8",
        },
        languages: &["ku-Kurmanji", "ku-Sorani"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-he",
            name: "TinyASR he",
            quantization: "INT4",
            file_name: "tinyasr-he.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/he.tzf.gz",
            size: 37799563,
            sha256: "dcda824d137c690816796803af6dfccaab82beb3a1d9387e446803b12aa2d365",
        },
        languages: &["he"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-id-ms",
            name: "TinyASR id, ms",
            quantization: "INT4",
            file_name: "tinyasr-id-ms.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/id-ms.tzf.gz",
            size: 31307736,
            sha256: "5f4dc3a9a59b4ffbac3dfcef3cbd487c1859cb3967f38c1400e7a85230ae7eac",
        },
        languages: &["id", "ms"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-vi",
            name: "TinyASR vi",
            quantization: "INT4",
            file_name: "tinyasr-vi.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/vi.tzf.gz",
            size: 36794068,
            sha256: "57435cb0ccc03aabd571b15fe550dcb5474f7abc75d4e7f541aaa7d5cf6d25fe",
        },
        languages: &["vi"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-th-lo",
            name: "TinyASR th, lo",
            quantization: "INT4",
            file_name: "tinyasr-th-lo.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/th-lo.tzf.gz",
            size: 36804870,
            sha256: "0293cfe94a3a344c308365e348570427d6436f7bcc737da961d69eedc4c2b7d8",
        },
        languages: &["th", "lo"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-my",
            name: "TinyASR my",
            quantization: "INT4",
            file_name: "tinyasr-my.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/my.tzf.gz",
            size: 35838550,
            sha256: "d0deec7b8c745e5f66424c3b98e745d300b0c5f881372a040216dfcbdffda7ce",
        },
        languages: &["my"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-en-km",
            name: "TinyASR km",
            quantization: "INT4",
            file_name: "tinyasr-en-km.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/en-km.tzf.gz",
            size: 30127841,
            sha256: "3c967ecf85208ef859f8610084df306b844f01a82f072aeda1413f960774d590",
        },
        languages: &["km"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-tr-az",
            name: "TinyASR tr, az",
            quantization: "INT4",
            file_name: "tinyasr-tr-az.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/tr-az.tzf.gz",
            size: 31313496,
            sha256: "8c24de3262e4615cb0734a32be7ebf9e48eaddf60d9a9bfd4f95d16bb0691a78",
        },
        languages: &["tr", "az"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-uz",
            name: "TinyASR uz-Latn, uz-Latin-Russian, uz-Cyrl",
            quantization: "INT4",
            file_name: "tinyasr-uz.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/uz.tzf.gz",
            size: 34192838,
            sha256: "28593eb4d94907077162a508c3953913e25ee1ae7e1c49888812e86e4a955546",
        },
        languages: &["uz-Latn", "uz-Latin-Russian", "uz-Cyrl"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-kk-ky",
            name: "TinyASR kk, ky",
            quantization: "INT4",
            file_name: "tinyasr-kk-ky.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/kk-ky.tzf.gz",
            size: 37766858,
            sha256: "9af0bc3bb49824d7c5e02a9f81118b19d5d8984af75479a8ab18e8e0ccc7bd12",
        },
        languages: &["kk", "ky"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-tg",
            name: "TinyASR tg",
            quantization: "INT4",
            file_name: "tinyasr-tg.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/tg.tzf.gz",
            size: 36742394,
            sha256: "362f72d70df36b7c7dfeb78b440165d2c3035468dcb39eed0997aa371ebe2f69",
        },
        languages: &["tg"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-tk",
            name: "TinyASR tk",
            quantization: "INT4",
            file_name: "tinyasr-tk.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/tk.tzf.gz",
            size: 36778359,
            sha256: "17c8a03f92f6a80f3d20536fea81b685b8fe801f7b2226c767cf0f27fb27c967",
        },
        languages: &["tk"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-mn",
            name: "TinyASR mn",
            quantization: "INT4",
            file_name: "tinyasr-mn.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/mn.tzf.gz",
            size: 36715471,
            sha256: "4ad0c074a4996f2e7de27a96504b5967fb53dc218b1c701c7c7b34d87f50f295",
        },
        languages: &["mn"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-tt-ba",
            name: "TinyASR tt, ba",
            quantization: "INT4",
            file_name: "tinyasr-tt-ba.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/tt-ba.tzf.gz",
            size: 37754681,
            sha256: "3417ec872ce7cd9fff0935534a01d788d05b66d5c3e1b6c84f2b46d020442052",
        },
        languages: &["tt", "ba"],
    },
    TinyPack {
        spec: ModelSpec {
            id: "tinyasr-ka-hy",
            name: "TinyASR ka, hy",
            quantization: "INT4",
            file_name: "tinyasr-ka-hy.tzf.gz",
            url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/ka-hy.tzf.gz",
            size: 36813389,
            sha256: "28977ea8f4dae34968e1bc8f717dc8c34773fdbad97e5991c4fa369e22e5d73b",
        },
        languages: &["ka", "hy"],
    },
];
