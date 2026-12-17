# Optional unsigned candidate runners

No workflow currently uses self-hosted runners. A future explicit boolean dispatch input, default false, could select `[self-hosted, Windows, X64, invid-candidate]` for Windows candidates and `[self-hosted, Linux, X64, invid-candidate]` for the Linux release host. Use the normal hosted labels otherwise.

Allow this only for owner-started and owner-triggered `workflow_dispatch` unsigned candidates on develop. This repository is public: never route `pull_request` or `pull_request_target` events to these machines, even for an internal PR. Candidate jobs receive no signing or publishing credentials; isolate a runner account from the release host's credentials and interactive owner account.

Keep `production-signing` on hosted runners with the same owner approval and tree/hash provenance gates. A warm target directory saves compilation time, but wipe it if any build or check fails before accepting another candidate. Do not use failed output as a trusted cache. Reusing a passing candidate still requires an identical git tree and verified artifact hashes.
