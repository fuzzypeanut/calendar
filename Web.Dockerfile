FROM node@sha256:49f7adaf9f1574bc45c20ea317139b39a59d7e758d0e93745e112fd85cb42623 AS build
WORKDIR /src/components/calendar
COPY components/calendar/package*.json ./
RUN npm ci && ln -s calendar/node_modules ../node_modules
COPY components/design-system ../design-system
COPY components/calendar/web web
COPY components/calendar/tsconfig.json ./
RUN npm run check && npm run build

FROM mcr.microsoft.com/playwright@sha256:2f05f8a734509a7b3f26a912639488ee08f58a7b292d14d62271bcff9038768f AS browser
WORKDIR /test
COPY --from=build /src/components/calendar/dist/main.js ./
COPY --from=build /src/components/calendar/node_modules/playwright-core ./node_modules/playwright-core
COPY components/calendar/tests/browser.mjs ./
COPY components/design-system/src/tokens.css components/design-system/src/workspace.css components/design-system/src/public.css ./
RUN node browser.mjs

FROM scratch AS artifact
COPY --from=build /src/components/calendar/dist /dist
