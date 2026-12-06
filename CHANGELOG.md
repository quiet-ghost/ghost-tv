# Changelog

## [0.1.0](https://github.com/quiet-ghost/ghost-tv/compare/v0.0.1...v0.1.0) (2026-12-06)


### Features

* **player:** build ghost-player on Windows ([90220a9](https://github.com/quiet-ghost/ghost-tv/commit/90220a9641af76406a526315687848e2e26455a4))
* **player:** show what's buffered on the seek bar ([#18](https://github.com/quiet-ghost/ghost-tv/issues/18)) ([4decf68](https://github.com/quiet-ghost/ghost-tv/commit/4decf686e8c956989f0731031d92cc548b7a71a3))
* **release:** Windows installer and release job ([#19](https://github.com/quiet-ghost/ghost-tv/issues/19)) ([2f9ea89](https://github.com/quiet-ghost/ghost-tv/commit/2f9ea897506efb3dd44f872da39bd76e10096874))
* **signin:** browser sign-in import on Windows ([#9](https://github.com/quiet-ghost/ghost-tv/issues/9)) ([0665cc9](https://github.com/quiet-ghost/ghost-tv/commit/0665cc92b334a6ebb3ff14c78a4caa338b4e09fe))
* **signin:** keep secrets in Windows Credential Manager ([#11](https://github.com/quiet-ghost/ghost-tv/issues/11)) ([b9d6607](https://github.com/quiet-ghost/ghost-tv/commit/b9d6607953e65b75373357e80c2fe775020e2015))
* **tools:** update yt-dlp and Streamlink from a signed list ([#20](https://github.com/quiet-ghost/ghost-tv/issues/20)) ([d402189](https://github.com/quiet-ghost/ghost-tv/commit/d4021892b722aa5c5fe74fae9e7f9cf32631a850))
* Windows process handling and shell integration ([#8](https://github.com/quiet-ghost/ghost-tv/issues/8)) ([40c2773](https://github.com/quiet-ghost/ghost-tv/commit/40c2773877c0262a90878d18622f1fd2ee4a4ae7))
* **worker:** YouTube worker as a Windows executable ([#13](https://github.com/quiet-ghost/ghost-tv/issues/13)) ([523a48a](https://github.com/quiet-ghost/ghost-tv/commit/523a48a4b5742b996de340c225b40321143a2eae))


### Bug Fixes

* **dev:** scripts/dev --release finds the YouTube worker ([#16](https://github.com/quiet-ghost/ghost-tv/issues/16)) ([2de56de](https://github.com/quiet-ghost/ghost-tv/commit/2de56de069f87fb50986233849390827d742b001))
* **player:** flicker on Intel GPUs with the GPU-only frame path ([#6](https://github.com/quiet-ghost/ghost-tv/issues/6)) ([25dc1b3](https://github.com/quiet-ghost/ghost-tv/commit/25dc1b39fbb647d29b604b9953c0914adc006928))
* **player:** start with a libmpv built without Lua ([#22](https://github.com/quiet-ghost/ghost-tv/issues/22)) ([0bb5189](https://github.com/quiet-ghost/ghost-tv/commit/0bb5189ad26d9ca2a09aa0e42129195a75179306))
* **player:** YouTube streams stop pausing to buffer ([#23](https://github.com/quiet-ghost/ghost-tv/issues/23)) ([f669a73](https://github.com/quiet-ghost/ghost-tv/commit/f669a738174a43304ac6e7a3bfad37504518450f))
* **signin:** keep vault saves and sign-out in order ([#12](https://github.com/quiet-ghost/ghost-tv/issues/12)) ([9776c13](https://github.com/quiet-ghost/ghost-tv/commit/9776c1369389e4745d154cd09257b9372aa3c7d9))
* **signin:** Windows sign-in window says to close it to finish ([#14](https://github.com/quiet-ghost/ghost-tv/issues/14)) ([c2b42e3](https://github.com/quiet-ghost/ghost-tv/commit/c2b42e300b169af5f5cf9f6ae87076197ed38c46))
* **telemetry:** scrub Windows profile paths from crash reports ([#15](https://github.com/quiet-ghost/ghost-tv/issues/15)) ([4d6fb90](https://github.com/quiet-ghost/ghost-tv/commit/4d6fb90816670a625b1a3d1754bc8c95686c2d65))


### Performance

* **worker:** load only the Sentry integrations the worker uses ([#7](https://github.com/quiet-ghost/ghost-tv/issues/7)) ([24f1a04](https://github.com/quiet-ghost/ghost-tv/commit/24f1a04f4fce56a8c00b72f84c0aa467e8e379f3))
