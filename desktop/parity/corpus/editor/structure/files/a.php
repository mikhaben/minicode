<?php
$release = trim((string) @file_get_contents(__DIR__ . '/RELEASE'));
$features = [];
foreach (['offline', 'prefetch', 'badges'] as $flag) {
    $features[$flag] = getenv('LANTERN_' . strtoupper($flag)) === '1';
}
if (PHP_SAPI !== 'cli') {
    header('Content-Type: application/javascript');
    header('X-Release: ' . $release);
}
?>
// Lantern's offline worker. The page registers it once; each release gets
// its own cache so a new deploy never serves files from the previous one.
//
// Three kinds of request:
//   - catalogue pages: network first, cached copy when offline
//   - static assets: cache first, refreshed in the background
//   - API calls: never cached

const RELEASE = '<?= $release ?>'; const FEATURES = <?= json_encode($features) ?>;
const STATIC_CACHE = 'lantern-static-' + RELEASE;
const PAGE_CACHE = 'lantern-pages-' + RELEASE;
const OFFLINE_PAGE = '/offline.html';
const API_PREFIX = '/api/';
const PAGE_TIMEOUT_MS = 4000;

const PRECACHE = [
  '/assets/icons/icon-01.svg',
  '/assets/lanterns/lantern-01.webp',
  '/assets/banners/banner-01.webp',
  '/assets/fonts/font-01.woff2',
  '/assets/icons/icon-02.svg',
  '/assets/lanterns/lantern-02.webp',
  '/assets/banners/banner-02.webp',
  '/assets/fonts/font-02.woff2',
  '/assets/icons/icon-03.svg',
  '/assets/lanterns/lantern-03.webp',
  '/assets/banners/banner-03.webp',
  '/assets/fonts/font-03.woff2',
  '/assets/icons/icon-04.svg',
  '/assets/lanterns/lantern-04.webp',
  '/assets/banners/banner-04.webp',
  '/assets/fonts/font-04.woff2',
  '/assets/icons/icon-05.svg',
  '/assets/lanterns/lantern-05.webp',
  '/assets/banners/banner-05.webp',
  '/assets/fonts/font-05.woff2',
  '/assets/icons/icon-06.svg',
  '/assets/lanterns/lantern-06.webp',
  '/assets/banners/banner-06.webp',
  '/assets/fonts/font-06.woff2',
  '/assets/icons/icon-07.svg',
  '/assets/lanterns/lantern-07.webp',
  '/assets/banners/banner-07.webp',
  '/assets/fonts/font-07.woff2',
  '/assets/icons/icon-08.svg',
  '/assets/lanterns/lantern-08.webp',
  '/assets/banners/banner-08.webp',
  '/assets/fonts/font-08.woff2',
  '/assets/icons/icon-09.svg',
  '/assets/lanterns/lantern-09.webp',
  '/assets/banners/banner-09.webp',
  '/assets/fonts/font-09.woff2',
  '/assets/icons/icon-10.svg',
  '/assets/lanterns/lantern-10.webp',
  '/assets/banners/banner-10.webp',
  '/assets/fonts/font-10.woff2',
  '/assets/icons/icon-11.svg',
  '/assets/lanterns/lantern-11.webp',
  '/assets/banners/banner-11.webp',
  '/assets/fonts/font-11.woff2',
  '/assets/icons/icon-12.svg',
  '/assets/lanterns/lantern-12.webp',
  '/assets/banners/banner-12.webp',
  '/assets/fonts/font-12.woff2',
  '/assets/icons/icon-13.svg',
  '/assets/lanterns/lantern-13.webp',
  '/assets/banners/banner-13.webp',
  '/assets/fonts/font-13.woff2',
  '/assets/icons/icon-14.svg',
  '/assets/lanterns/lantern-14.webp',
  '/assets/banners/banner-14.webp',
  '/assets/fonts/font-14.woff2',
  '/assets/icons/icon-15.svg',
  '/assets/lanterns/lantern-15.webp',
  '/assets/banners/banner-15.webp',
  '/assets/fonts/font-15.woff2',
  '/assets/icons/icon-16.svg',
  '/assets/lanterns/lantern-16.webp',
  '/assets/banners/banner-16.webp',
  '/assets/fonts/font-16.woff2',
  '/assets/icons/icon-17.svg',
  '/assets/lanterns/lantern-17.webp',
  '/assets/banners/banner-17.webp',
  '/assets/fonts/font-17.woff2',
  '/assets/icons/icon-18.svg',
  '/assets/lanterns/lantern-18.webp',
  '/assets/banners/banner-18.webp',
  '/assets/fonts/font-18.woff2',
  '/assets/icons/icon-19.svg',
  '/assets/lanterns/lantern-19.webp',
  '/assets/banners/banner-19.webp',
  '/assets/fonts/font-19.woff2',
  '/assets/icons/icon-20.svg',
  '/assets/lanterns/lantern-20.webp',
  '/assets/banners/banner-20.webp',
  '/assets/fonts/font-20.woff2',
  '/assets/icons/icon-21.svg',
  '/assets/lanterns/lantern-21.webp',
  '/assets/banners/banner-21.webp',
  '/assets/fonts/font-21.woff2',
  '/assets/icons/icon-22.svg',
  '/assets/lanterns/lantern-22.webp',
  '/assets/banners/banner-22.webp',
  '/assets/fonts/font-22.woff2',
  '/assets/icons/icon-23.svg',
  '/assets/lanterns/lantern-23.webp',
  '/assets/banners/banner-23.webp',
  '/assets/fonts/font-23.woff2',
  '/assets/icons/icon-24.svg',
  '/assets/lanterns/lantern-24.webp',
  '/assets/banners/banner-24.webp',
  '/assets/fonts/font-24.woff2',
  '/assets/icons/icon-25.svg',
  '/assets/lanterns/lantern-25.webp',
  '/assets/banners/banner-25.webp',
  '/assets/fonts/font-25.woff2',
  '/assets/icons/icon-26.svg',
  '/assets/lanterns/lantern-26.webp',
  '/assets/banners/banner-26.webp',
  '/assets/fonts/font-26.woff2',
  '/assets/icons/icon-27.svg',
  '/assets/lanterns/lantern-27.webp',
  '/assets/banners/banner-27.webp',
  '/assets/fonts/font-27.woff2',
  '/assets/icons/icon-28.svg',
  '/assets/lanterns/lantern-28.webp',
  '/assets/banners/banner-28.webp',
  '/assets/fonts/font-28.woff2',
  '/assets/icons/icon-29.svg',
  '/assets/lanterns/lantern-29.webp',
  '/assets/banners/banner-29.webp',
  '/assets/fonts/font-29.woff2',
  '/assets/icons/icon-30.svg',
  '/assets/lanterns/lantern-30.webp',
  '/assets/banners/banner-30.webp',
  '/assets/fonts/font-30.woff2',
  '/assets/icons/icon-31.svg',
  '/assets/lanterns/lantern-31.webp',
  '/assets/banners/banner-31.webp',
  '/assets/fonts/font-31.woff2',
  '/assets/icons/icon-32.svg',
  '/assets/lanterns/lantern-32.webp',
  '/assets/banners/banner-32.webp',
  '/assets/fonts/font-32.woff2',
  '/assets/icons/icon-33.svg',
  '/assets/lanterns/lantern-33.webp',
  '/assets/banners/banner-33.webp',
  '/assets/fonts/font-33.woff2',
  '/assets/icons/icon-34.svg',
  '/assets/lanterns/lantern-34.webp',
  '/assets/banners/banner-34.webp',
  '/assets/fonts/font-34.woff2',
  '/assets/icons/icon-35.svg',
  '/assets/lanterns/lantern-35.webp',
  '/assets/banners/banner-35.webp',
  '/assets/fonts/font-35.woff2',
  '/assets/icons/icon-36.svg',
  '/assets/lanterns/lantern-36.webp',
  '/assets/banners/banner-36.webp',
  '/assets/fonts/font-36.woff2',
  '/assets/icons/icon-37.svg',
  '/assets/lanterns/lantern-37.webp',
  '/assets/banners/banner-37.webp',
  '/assets/fonts/font-37.woff2',
  '/assets/icons/icon-38.svg',
  '/assets/lanterns/lantern-38.webp',
  '/assets/banners/banner-38.webp',
  '/assets/fonts/font-38.woff2',
  '/assets/icons/icon-39.svg',
  '/assets/lanterns/lantern-39.webp',
  '/assets/banners/banner-39.webp',
  '/assets/fonts/font-39.woff2',
  '/assets/icons/icon-40.svg',
  '/assets/lanterns/lantern-40.webp',
  '/assets/banners/banner-40.webp',
  '/assets/fonts/font-40.woff2',
  '/assets/icons/icon-41.svg',
  '/assets/lanterns/lantern-41.webp',
  '/assets/banners/banner-41.webp',
  '/assets/fonts/font-41.woff2',
  '/assets/icons/icon-42.svg',
  '/assets/lanterns/lantern-42.webp',
  '/assets/banners/banner-42.webp',
  '/assets/fonts/font-42.woff2',
  '/assets/icons/icon-43.svg',
  '/assets/lanterns/lantern-43.webp',
  '/assets/banners/banner-43.webp',
  '/assets/fonts/font-43.woff2',
  '/assets/icons/icon-44.svg',
  '/assets/lanterns/lantern-44.webp',
  '/assets/banners/banner-44.webp',
  '/assets/fonts/font-44.woff2',
  '/assets/icons/icon-45.svg',
  '/assets/lanterns/lantern-45.webp',
  '/assets/banners/banner-45.webp',
  '/assets/fonts/font-45.woff2',
  '/assets/icons/icon-46.svg',
  '/assets/lanterns/lantern-46.webp',
  '/assets/banners/banner-46.webp',
  '/assets/fonts/font-46.woff2',
  '/assets/icons/icon-47.svg',
  '/assets/lanterns/lantern-47.webp',
  '/assets/banners/banner-47.webp',
  '/assets/fonts/font-47.woff2',
  '/assets/icons/icon-48.svg',
  '/assets/lanterns/lantern-48.webp',
  '/assets/banners/banner-48.webp',
  '/assets/fonts/font-48.woff2',
  '/assets/icons/icon-49.svg',
  '/assets/lanterns/lantern-49.webp',
  '/assets/banners/banner-49.webp',
  '/assets/fonts/font-49.woff2',
  '/assets/icons/icon-50.svg',
  '/assets/lanterns/lantern-50.webp',
  '/assets/banners/banner-50.webp',
  '/assets/fonts/font-50.woff2',
  '/assets/icons/icon-51.svg',
  '/assets/lanterns/lantern-51.webp',
  '/assets/banners/banner-51.webp',
  '/assets/fonts/font-51.woff2',
  '/assets/icons/icon-52.svg',
  '/assets/lanterns/lantern-52.webp',
  '/assets/banners/banner-52.webp',
  '/assets/fonts/font-52.woff2',
  '/assets/icons/icon-53.svg',
  '/assets/lanterns/lantern-53.webp',
  '/assets/banners/banner-53.webp',
  '/assets/fonts/font-53.woff2',
  '/assets/icons/icon-54.svg',
  '/assets/lanterns/lantern-54.webp',
];

self.addEventListener('install', (event) => {
  event.waitUntil(
    caches.open(STATIC_CACHE).then((cache) => cache.addAll(PRECACHE.concat([OFFLINE_PAGE])))
  );
  self.skipWaiting();
});

self.addEventListener('activate', (event) => {
  event.waitUntil(
    caches.keys().then((names) =>
      Promise.all(
        names
          .filter((name) => name.startsWith('lantern-'))
          .filter((name) => name !== STATIC_CACHE && name !== PAGE_CACHE)
          .map((name) => caches.delete(name))
      )
    )
  );
  self.clients.claim();
});

self.addEventListener('fetch', (event) => {
  const request = event.request;
  if (request.method !== 'GET') {
    return;
  }
  const url = new URL(request.url);
  if (url.origin !== self.location.origin || url.pathname.startsWith(API_PREFIX)) {
    return;
  }
  if (request.mode === 'navigate') {
    event.respondWith(pageResponse(request));
    return;
  }

  // Static files: answer from the cache when possible. Pages ask for them
  // with a "?<release>" suffix, so the lookup ignores the query string.
  event.respondWith(staticResponse(request));
});

async function staticResponse(request) {
  const cache = await caches.open(STATIC_CACHE);
  const cached = await cache.match(request, { ignoreSearch: true });
  const refresh = fetch(request)
    .then((response) => {
      if (response.ok) {
        cache.put(request, response.clone());
      }
      return response;
    })
    .catch(() => cached);
  return cached || refresh;
}

async function pageResponse(request) {
  const cache = await caches.open(PAGE_CACHE);
  try {
    const response = await withTimeout(fetch(request), PAGE_TIMEOUT_MS);
    if (response.ok) {
      cache.put(request, response.clone());
    }
    return response;
  } catch (error) {
    const cached = await cache.match(request);
    return cached || (await caches.match(OFFLINE_PAGE));
  }
}

function withTimeout(promise, ms) {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error('timed out after ' + ms + ' ms')), ms);
    promise.then(
      (value) => {
        clearTimeout(timer);
        resolve(value);
      },
      (error) => {
        clearTimeout(timer);
        reject(error);
      }
    );
  });
}

self.addEventListener('message', (event) => {
  const message = event.data || {};
  if (message.type === 'skip-waiting') {
    self.skipWaiting();
  }
  if (message.type === 'clear-pages') {
    event.waitUntil(caches.delete(PAGE_CACHE));
  }
  if (message.type === 'features') {
    event.source.postMessage({ type: 'features', features: FEATURES });
  }
});

const BADGE_COLOURS = {
  amber1: '#000000',
  copper1: '#377a4f',
  jade1: '#6ef49e',
  slate1: '#a66eed',
  ivory1: '#dde93c',
  coral1: '#15638c',
  teal1: '#4cdddb',
  plum1: '#84582a',
  amber2: '#bbd279',
  copper2: '#f34cc8',
  jade2: '#2ac718',
  slate2: '#624167',
  ivory2: '#99bbb6',
  coral2: '#d13605',
  teal2: '#08b055',
  plum2: '#402aa4',
  amber3: '#77a4f3',
  copper3: '#af1f42',
  jade3: '#e69991',
  slate3: '#1e13e1',
  ivory3: '#558e30',
  coral3: '#8d087f',
  teal3: '#c482ce',
  plum3: '#fbfd1d',
  amber4: '#33776d',
  copper4: '#6af1bc',
};
