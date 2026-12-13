# S6A.2 prospective Markdown history selection

Status: record only. It is not an approval, a registration of any history pair, an A8 count or an S6 acceptance; the owner's decisions on the sampling choice are in [status.md](status.md), and the pins it refers to are listed in `eval/corpora.toml` (batch 1, development entries `markdown-api-guidelines` and `markdown-nomicon`).

2026-12-13 KST. This record freezes the selection before document qualification. It does not register any history pair, authorize retrieval, or count a case toward A8. Only entries and pins on the approved allow-list on main may be used. The allow-list remains the sole input to the retrieval and replay tools.

## How the sample was selected

The owner fixed the four external project IDs and primary commits before the split. For Markdown batch 1, the lowest two BLAKE3 hashes of the four UTF-8 IDs determine the held-out projects. The development projects below follow the approved sampling choice of 20 single-parent changes per project. Each history stays under its own project ID. No held-out history or later internal source enters the sample.

Start at the fixed primary and visit at most 200 children, always taking the first parent in Git order. Skip a merge as a selection but count its visit. Select each single-parent child with its direct parent until 20 are selected for that project. The direction is parent to child. Do not sort by date or filter by paths, file type, size, digest, relevance, breakage or any product answer. The first selected parent is the alternate. The last selected parent closes the last edge without another counted visit.

| Development project | Primary SHA | Visits | Merges skipped | Selected | Distinct endpoints | Pins including primary |
|---|---|---:|---:|---:|---:|---:|
| [rust-lang/api-guidelines](https://github.com/rust-lang/api-guidelines/commit/97a0969cb07fe4cabb0eed8a56234053f47d83dc) | `97a0969cb07fe4cabb0eed8a56234053f47d83dc` | 63 | 43 | 20 | 24 | 25 |
| [rust-lang/nomicon](https://github.com/rust-lang/nomicon/commit/b0bb569883a3e65ab19d4f1adf1b8dbc1629d0a6) | `b0bb569883a3e65ab19d4f1adf1b8dbc1629d0a6` | 92 | 72 | 20 | 31 | 32 |

The REST Git commit records and the independent reconstruction from GraphQL commit metadata agreed on all 157 observations, including the two final parent records. Selection took place before candidate body access. The owner-authorized development manifest, containing both ordered selections and the pin and tree inventory, has SHA-256 `C93502527B5832AB5223DC03404CDC73C69BC11B8ECBEEC953550A692CBEFE14`. The separate text projection below can be checked independently.

## Ordered development inventory

Each line contains the project ID, one-based selection number, one-based visit number, before SHA and after SHA, separated by one ASCII space. The SHA-256 of exactly the 40 UTF-8 lines between the fences, with LF after each line and no BOM, is `5F3747B8FFD6689DE19F7FFB39DC0B937BB44D1B217EDEAE3620671A69E6545D`.

```text
markdown-api-guidelines 1 18 1ab86e2f2f5e9c894f9785fc15c66e87499e59f5 91939a78784e97ec3e2d84abed905738a7fd4224
markdown-api-guidelines 2 19 71470880846acaa5b6b63ad2c17677b9cea7b0bd 1ab86e2f2f5e9c894f9785fc15c66e87499e59f5
markdown-api-guidelines 3 20 6fbf64040c3baccca639eee9e5e6014f5ba71bcb 71470880846acaa5b6b63ad2c17677b9cea7b0bd
markdown-api-guidelines 4 24 4b1cef4abb9211acb2a970537fd4f8ea336abf74 d24bc130d99dcbba54753d14f53ff84488621541
markdown-api-guidelines 5 42 bfaa067f5b49c8d678dd8d0138e2f8ce52b2717d dfc5dfa7af463c4b8c19e9591c04b8b63582c9c1
markdown-api-guidelines 6 43 6059365a48b6902fd089501e222cf09a0e23387a bfaa067f5b49c8d678dd8d0138e2f8ce52b2717d
markdown-api-guidelines 7 44 265ff5ec3719aab739cc0f0bbf390a1c6bdc79a2 6059365a48b6902fd089501e222cf09a0e23387a
markdown-api-guidelines 8 45 cf6e71e857a5e0233c2663c6d75c2f0e73626c29 265ff5ec3719aab739cc0f0bbf390a1c6bdc79a2
markdown-api-guidelines 9 52 ac585b708c07236142d420fc680a21e08367a271 df9c5e2ed3cc6ad95d624ee46b7162248d4175fd
markdown-api-guidelines 10 53 e8ca2598f15a48928de2781759c1994e04fb1a0f ac585b708c07236142d420fc680a21e08367a271
markdown-api-guidelines 11 54 6517a12443deeef142be5fe6e3ded33a0cc05414 e8ca2598f15a48928de2781759c1994e04fb1a0f
markdown-api-guidelines 12 55 b36cc0d2e232a757c2eef8fd752a8a296798f4bd 6517a12443deeef142be5fe6e3ded33a0cc05414
markdown-api-guidelines 13 56 9b4a4d8dc3a63a54fe2cc83e8cba1d87ca60faf9 b36cc0d2e232a757c2eef8fd752a8a296798f4bd
markdown-api-guidelines 14 57 89d17833ed793517453235d9c3046c85fd2f7d88 9b4a4d8dc3a63a54fe2cc83e8cba1d87ca60faf9
markdown-api-guidelines 15 58 73a37d640841765dd29d930966f54aa68c4a8152 89d17833ed793517453235d9c3046c85fd2f7d88
markdown-api-guidelines 16 59 5ac0bd004341f6d90f43cd7c325fe845e904c477 73a37d640841765dd29d930966f54aa68c4a8152
markdown-api-guidelines 17 60 b1922549f5a9432ef41f39bccc0ccd947bf2267b 5ac0bd004341f6d90f43cd7c325fe845e904c477
markdown-api-guidelines 18 61 e0810c51a676718e5645b0dede67d9329f2da110 b1922549f5a9432ef41f39bccc0ccd947bf2267b
markdown-api-guidelines 19 62 e17bacf6f304e09fd8909e249a622d0f3696370c e0810c51a676718e5645b0dede67d9329f2da110
markdown-api-guidelines 20 63 c10b4e5aca8e33f23bcefef984dbd2e1f9c19852 e17bacf6f304e09fd8909e249a622d0f3696370c
markdown-nomicon 1 55 f6bd083c4ccfc4ce6699b8b4154e3c45c5a27a8c 6bc2415218d4dd0cb01433d8320f5ccf79c343a1
markdown-nomicon 2 56 360a768c6d4fc5910e9c849d793c82f9f3bf3936 f6bd083c4ccfc4ce6699b8b4154e3c45c5a27a8c
markdown-nomicon 3 57 83d015105e6d490fc30d6c95da1e56152a50e228 360a768c6d4fc5910e9c849d793c82f9f3bf3936
markdown-nomicon 4 59 ddfa4214487686e91b21aa29afb972c08a8f0d5b 1842257814919fa62e81bdecd5e8f95be2839dbb
markdown-nomicon 5 60 e3f3af69dce71cd37a785bccb7e58449197d940c ddfa4214487686e91b21aa29afb972c08a8f0d5b
markdown-nomicon 6 64 c369e4b489332f8721fbae630354fa83385d457d 302b995bcb24b70fd883980fd174738c3a10b705
markdown-nomicon 7 65 927dfbdffcd1f1389276e00a8a2ee3afc892b2f8 c369e4b489332f8721fbae630354fa83385d457d
markdown-nomicon 8 69 1f3e4cd4fd88b5b5d45feb86a11b6d2f93e5a974 b5f7500fc40775096c2bbd204eae096612cf9047
markdown-nomicon 9 71 2d3e6f67d5293651180f977ccef60ef7778ae952 79b53665a7c61d171fb8c5ad0b73b371f9ee6ba7
markdown-nomicon 10 72 bd1829d235296952bf72ca55635e360584b8805e 2d3e6f67d5293651180f977ccef60ef7778ae952
markdown-nomicon 11 75 03fa5be4590abc32b8294f105c3e3a873ab16b50 960d610e7f33889a2577f5f17c26f0d5c82b30df
markdown-nomicon 12 76 8ca261268068d80c0969260fff15199bad87b587 03fa5be4590abc32b8294f105c3e3a873ab16b50
markdown-nomicon 13 78 ae406aa5287a9e025abb72343aaceec98458c117 dd37e21ccee43918ed18a71581bb2af537ffe4fc
markdown-nomicon 14 79 03fbddb1f0e0adc8c9cc98df1e7562b608594036 ae406aa5287a9e025abb72343aaceec98458c117
markdown-nomicon 15 81 9c73283775466d22208a0b28afcab44db4c0cc10 05532356e7a4dbea2330aabb77611f5179493bb8
markdown-nomicon 16 82 f53bfa056929217870a5d2df1366d2e7ba35096d 9c73283775466d22208a0b28afcab44db4c0cc10
markdown-nomicon 17 87 70db9e4189f64d1d8e2451b1046111fb356b6dc2 8d1e4dccf71114ff56f328f671f2026d8e6b62a2
markdown-nomicon 18 88 155ea82ab0dba3ff57834197a0dec57003f49e6e 70db9e4189f64d1d8e2451b1046111fb356b6dc2
markdown-nomicon 19 90 16ad2674ec2a566dce7bc6731df57453cf5b9697 3a43983b76174342b7dbd3e12ea2c49f762e52be
markdown-nomicon 20 92 7284d091648b09e39269f201f116858334124f85 09044272ec515a23df6952be85751b21c183f5cc
```

## What remains unverified

The sample includes shared endpoints. Nomicon selections 17 and 18 have inverse raw tree transitions under different commit pairs. Keep both in the audit. They are not independent evidence of two failures.

After the protected pin listing is approved on main, check the complete stripped trees and document context of every selected transition independently. A real document change or a witnessed change to an actual document reference's proof is required for credit. Keep unrelated, unchanged, repeated and zero-event cases in the audit with explicit dispositions. Only the first occurrence of an equivalent ordered pair of stripped tree digests may count. Register qualifying pairs in a separate reviewed change. Preserve the minimum of 20 distinct qualifying pairs overall, actual positive cases and unaffected controls. A shortfall requires review before scoring or extractor work. Do not substitute later commits for unsuitable cases.
