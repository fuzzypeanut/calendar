# Calendar frontend module: one signed ES module, dist/main.js. The `artifact` image only carries the build
# output; package.py reads dist/main.js and binds its digest into the manifest. The `browser` target runs the
# Chromium fixture suite (tests/browser.mjs) against the built module.
FROM node@sha256:49f7adaf9f1574bc45c20ea317139b39a59d7e758d0e93745e112fd85cb42623 AS build
# The design system is not yet on npm (PRD 0052 D-3). The module imports it from the platform repository at
# this exact commit, which must equal the platform commit in compat/suite.json; tests/compat.sh checks it and
# overrides it for the latest-platform run.
ARG FP_PLATFORM_COMMIT=6bb209cea7cf9bda5ffd7b0c6b9c889cd7175588
RUN git init -q /tmp/platform && \
    git -C /tmp/platform fetch -q --depth 1 https://github.com/fuzzypeanut/fuzzypeanut "$FP_PLATFORM_COMMIT" && \
    test "$(git -C /tmp/platform rev-parse FETCH_HEAD)" = "$FP_PLATFORM_COMMIT" && \
    mkdir -p /src/components && git -C /tmp/platform archive FETCH_HEAD components/design-system/src | tar -x -C /src && \
    rm -rf /tmp/platform
# The module keeps the platform layout (components/calendar next to components/design-system), so its sources
# stay identical to the platform copy until that copy is removed (PRD 0052 R-7).
WORKDIR /src/components/calendar
COPY package.json package-lock.json ./
RUN npm ci --ignore-scripts && ln -s calendar/node_modules ../node_modules
COPY tsconfig.json ./
COPY web web
RUN npm run check && npm run build

FROM mcr.microsoft.com/playwright@sha256:2f05f8a734509a7b3f26a912639488ee08f58a7b292d14d62271bcff9038768f AS browser
WORKDIR /test
COPY --from=build /src/components/calendar/dist/main.js ./
COPY --from=build /src/components/calendar/node_modules/playwright-core ./node_modules/playwright-core
COPY --from=build /src/components/design-system/src/tokens.css /src/components/design-system/src/workspace.css \
    /src/components/design-system/src/public.css ./
COPY tests/browser.mjs ./
RUN node browser.mjs

FROM scratch AS artifact
COPY --from=build /src/components/calendar/dist /dist
