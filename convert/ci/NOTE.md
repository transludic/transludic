<!-- SPDX-License-Identifier: Apache-2.0 -->
# CI for the conversion tooling: not enabled

`convert/ci/convert.yml` is a GitHub Actions workflow that runs `convert/check.sh`: the
repository-wide leak check and the conversion tooling's unit tests. It needs no game files.

It is kept here, outside `.github/workflows/`, on purpose: a workflow in that directory runs as
soon as it is pushed. Enabling CI is the repository owner's decision. To enable it:

1. Check that the pinned commit of `actions/checkout` is the v4.2.2 release
   (<https://github.com/actions/checkout/releases>), or pin the release you choose by its commit.
2. `git mv convert/ci/convert.yml .github/workflows/convert.yml` and commit.

The workflow has no permissions by default, gives its one job read access to the repository's
contents only, keeps no credentials in the checkout (`persist-credentials: false`), and runs no
third-party action besides the pinned checkout.

Until then, run `convert/check.sh` before committing.
