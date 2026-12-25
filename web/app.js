// The presmod web viewer. It reads a repository URL that mirrors a git host URL, such as
// /presmod/github.com/owner/repo/tree/main/src/lib.rs or
// /presmod/gitlab.example.com/owner/repo/tree/main/src/lib.rs, fetches the repository
// content, and renders the poster of the module with the WebAssembly build of presmod.

import init, { WasmProject, detect_language } from './pkg/presmod_wasm.js';

const SOURCE_EXTENSIONS = {
  python: ['py', 'pyx', 'pxd', 'pyi'],
  rust: ['rs'],
  cpp: ['h', 'hh', 'hpp', 'hxx', 'c', 'cc', 'cpp', 'cxx'],
  typescript: ['ts', 'tsx', 'mts', 'cts', 'js', 'jsx', 'mjs', 'cjs'],
};
// The project file of each language. A C/C++ or JavaScript/TypeScript project has no
// project file with settings, so it reads the settings file only. Any language can have the settings file.
const SETTINGS_FILES = { python: 'pyproject.toml', rust: 'Cargo.toml' };
const SHARED_SETTINGS_FILE = 'presmod.toml';

// The directories that hold dependencies or build output, whose files are not part of the
// project. The viewer does not fetch them.
const SKIPPED_DIRECTORIES = new Set(['target', 'node_modules', '.venv', 'venv', 'site-packages', '.git']);
// The directories of a C/C++ project that hold build output or sources of other projects.
// They are the default excludes of the command line, which the viewer also skips.
const CPP_SKIPPED_DIRECTORIES = new Set(['third_party', 'vendor', 'external', 'extern', 'subprojects', '_deps']);

// The directories of a JavaScript/TypeScript project that hold build output.
const TYPESCRIPT_SKIPPED_DIRECTORIES = new Set(['dist', 'build', 'out', 'coverage']);
// The files that can contain the name of a project without a project file.
const BUILD_FILES = { cpp: ['CMakeLists.txt', 'meson.build'], typescript: ['package.json'] };

// The number of files that are fetched at the same time.
const FETCH_CONCURRENCY = 8;

const statusElement = document.getElementById('status');
const container = document.getElementById('poster-container');
const repoForm = document.getElementById('repo-form');
const repoInput = document.getElementById('repo-input');
const refreshButton = document.getElementById('refresh-button');

function setStatus(message) {
  statusElement.textContent = message;
}

// Encodes each segment of a path, so that the slashes stay.
function encodePath(path) {
  return path.split('/').map(encodeURIComponent).join('/');
}

// Parses a viewer path such as /presmod/github.com/owner/repo/tree/main/src/lib.rs into
// its parts, or returns null when the path does not name a repository. The host is any
// git host: github.com, gitlab.com or a self-hosted GitLab instance. Both `tree` and
// `blob` URLs are accepted, and GitLab URLs can have a `/-/` before them. A GitLab
// project in a subgroup is not supported, because the path has one owner segment.
//
// A branch name can contain slashes, so the part after `tree` is ambiguous. `rest` has
// it as a whole, and `ref` and `target` are the split at the first slash.
function parseViewerPath(pathname) {
  const match = pathname.match(/^\/presmod\/([^/]+)\/([^/]+)\/([^/]+)\/(?:-\/)?(?:tree|blob)\/([^/]+)(?:\/(.*))?$/);
  if (!match) return null;
  const ref = decodeURIComponent(match[4]);
  const target = match[5] ? decodeURIComponent(match[5]) : '';
  return {
    host: match[1],
    owner: match[2],
    repo: match[3],
    ref,
    target,
    rest: target ? `${ref}/${target}` : ref,
  };
}

// Reads the repository from the `p` path parameter or from the individual parameters.
// The `api` parameter forces the API flavor, `github` or `gitlab`; without it the
// viewer detects the flavor of the host.
function readLocation() {
  const parameters = new URLSearchParams(location.search);
  // The `p` parameter has the original path, as the 404 page of the site sends it. After
  // the first render, the address bar has the viewer path itself.
  const path = parameters.get('p');
  const repository = parseViewerPath(path || location.pathname);
  if (repository) repository.api = parameters.get('api');
  if (repository || path) return repository;
  const host = parameters.get('host') || 'github.com';
  const owner = parameters.get('owner');
  const repo = parameters.get('repo');
  if (!owner || !repo) return null;
  return {
    host,
    owner,
    repo,
    ref: parameters.get('ref') || 'HEAD',
    target: parameters.get('target') || '',
    rest: null,
    api: parameters.get('api'),
  };
}

function viewerBase(repository) {
  return `/presmod/${repository.host}/${repository.owner}/${repository.repo}/tree/${encodePath(repository.ref)}`;
}

// The key of the access token in localStorage. A token is stored for one host, so that
// it is never sent to another host.
function tokenKey(repository) {
  return `presmod-pat:${repository.host}`;
}

// Resolves the ref to a commit SHA with one API request, which the cache in IndexedDB
// keeps across visits. HEAD resolves to the default branch. GitHub and GitLab both
// expose the refs over their API; the git smart HTTP endpoint sends no CORS header, so
// the browser cannot read it.
async function resolveRef(repository, token) {
  if (repository.api === 'gitlab') {
    const project = encodeURIComponent(`${repository.owner}/${repository.repo}`);
    const base = `https://${repository.host}/api/v4/projects/${project}`;
    const headers = requestHeaders(repository, token);
    if (repository.ref === 'HEAD') {
      const response = await fetch(base, { headers });
      if (!response.ok) throw new Error(`Cannot fetch the project: ${response.status}.`);
      const info = await response.json();
      repository.ref = info.default_branch || 'main';
    }
    for (const [kind, name] of [['branches', repository.ref], ['tags', repository.ref]]) {
      const response = await fetch(`${base}/repository/${kind}/${encodeURIComponent(name)}`, { headers });
      if (response.ok) {
        const reference = await response.json();
        return { sha: reference.commit.id, resolvedRef: repository.ref };
      }
    }
    const commit = await fetch(`${base}/repository/commits/${encodeURIComponent(repository.ref)}`, { headers });
    if (commit.ok) {
      const info = await commit.json();
      return { sha: info.id, resolvedRef: repository.ref };
    }
    throw new Error(`The ref ${repository.ref} does not exist in ${repository.owner}/${repository.repo}.`);
  }
  const base = `https://api.${repository.host === 'github.com' ? 'github.com' : repository.host}${repository.host === 'github.com' ? '' : '/api/v3'}/repos/${repository.owner}/${repository.repo}`;
  const headers = { Accept: 'application/vnd.github+json', ...requestHeaders(repository, token) };
  if (repository.ref === 'HEAD') {
    const response = await fetch(base, { headers });
    if (!response.ok) throw new Error(`Cannot fetch the repository: ${response.status}.`);
    const info = await response.json();
    repository.ref = info.default_branch || 'main';
  }
  for (const kind of ['heads', 'tags']) {
    const response = await fetch(`${base}/git/ref/${kind}/${encodePath(repository.ref)}`, { headers });
    if (response.ok) {
      const reference = await response.json();
      return { sha: reference.object.sha, resolvedRef: repository.ref };
    }
  }
  const commit = await fetch(`${base}/commits/${encodePath(repository.ref)}`, { headers });
  if (commit.ok) {
    const info = await commit.json();
    return { sha: info.sha, resolvedRef: repository.ref };
  }
  throw new Error(`The ref ${repository.ref} does not exist in ${repository.owner}/${repository.repo}.`);
}

// Resolves the ref of a viewer path whose ref can contain slashes. The first split of the
// text after `tree` that names an existing ref is used, and the rest is the target.
async function resolveRefAndTarget(repository, token) {
  if (!repository.rest) return resolveRef(repository, token);
  const segments = repository.rest.split('/');
  let lastError = null;
  for (let count = 1; count <= Math.min(segments.length, 5); count += 1) {
    repository.ref = segments.slice(0, count).join('/');
    repository.target = segments.slice(count).join('/');
    try {
      return await resolveRef(repository, token);
    } catch (error) {
      lastError = error;
    }
  }
  throw lastError;
}

function requestHeaders(repository, token) {
  if (!token) return {};
  return repository.api === 'gitlab' ? { 'PRIVATE-TOKEN': token } : { Authorization: `Bearer ${token}` };
}

// Detects the API flavor of the host. github.com and gitlab.com are known; a self-hosted
// host is probed as GitLab first and as GitHub Enterprise second. The `api` URL parameter
// overrides the detection.
async function detectApi(repository, token) {
  if (repository.api === 'github' || repository.api === 'gitlab') return repository.api;
  if (repository.host === 'github.com') return 'github';
  if (repository.host === 'gitlab.com') return 'gitlab';
  const project = encodeURIComponent(`${repository.owner}/${repository.repo}`);
  const gitlabUrl = `https://${repository.host}/api/v4/projects/${project}/repository/tree?per_page=1`;
  if ((await fetch(gitlabUrl, { headers: requestHeaders({ api: 'gitlab', ...repository }, token) })).ok) return 'gitlab';
  const githubUrl = `https://${repository.host}/api/v3/repos/${repository.owner}/${repository.repo}`;
  if ((await fetch(githubUrl, { headers: requestHeaders({ api: 'github', ...repository }, token) })).ok) return 'github';
  throw new Error(`Cannot detect the API of ${repository.host}. Add ?api=gitlab or ?api=github to the URL.`);
}

// Fetches the recursive file tree of the commit, following the pagination of the API.
async function fetchTree(repository, sha, token) {
  if (repository.api === 'gitlab') {
    const project = encodeURIComponent(`${repository.owner}/${repository.repo}`);
    const paths = [];
    for (let page = 1; ; page += 1) {
      const url = `https://${repository.host}/api/v4/projects/${project}/repository/tree?recursive=true&ref=${sha}&per_page=100&page=${page}`;
      const response = await fetch(url, { headers: requestHeaders(repository, token) });
      if (!response.ok) throw new Error(`Cannot fetch the file tree: ${response.status}.`);
      const entries = await response.json();
      paths.push(...entries.filter((entry) => entry.type === 'blob').map((entry) => entry.path));
      if (entries.length < 100) return paths;
    }
  }
  const apiHost = repository.host === 'github.com' ? 'api.github.com' : repository.host;
  const apiPrefix = repository.host === 'github.com' ? '' : '/api/v3';
  const url = `https://${apiHost}${apiPrefix}/repos/${repository.owner}/${repository.repo}/git/trees/${sha}?recursive=1`;
  const response = await fetch(url, { headers: { Accept: 'application/vnd.github+json', ...requestHeaders(repository, token) } });
  if (!response.ok) throw new Error(`Cannot fetch the file tree: ${response.status}.`);
  const tree = await response.json();
  if (tree.truncated) throw new Error('The file tree is too large for the API; the repository is not supported yet.');
  return tree.tree.filter((entry) => entry.type === 'blob').map((entry) => entry.path);
}

// Fetches the content of one file, from the cache or from the host. github.com serves
// raw files from raw.githubusercontent.com, which has no API rate limit. A GitHub
// Enterprise host serves them through the contents API. GitLab serves them through its
// API, whose raw file endpoint has no CORS header, so the API file endpoint is used.
async function fetchFile(repository, sha, path, cache, token) {
  const key = `${repository.host}/${repository.owner}/${repository.repo}@${sha}/${path}`;
  const cached = await cache.get(key);
  if (cached !== undefined) return cached;
  let url;
  let headers = requestHeaders(repository, token);
  if (repository.api === 'gitlab') {
    url = `https://${repository.host}/api/v4/projects/${encodeURIComponent(`${repository.owner}/${repository.repo}`)}/repository/files/${encodeURIComponent(path)}/raw?ref=${sha}`;
  } else if (repository.host === 'github.com') {
    url = `https://raw.githubusercontent.com/${repository.owner}/${repository.repo}/${sha}/${encodePath(path)}`;
  } else {
    url = `https://${repository.host}/api/v3/repos/${repository.owner}/${repository.repo}/contents/${encodePath(path)}?ref=${sha}`;
    headers = { Accept: 'application/vnd.github.raw', ...headers };
  }
  const response = await fetch(url, { headers });
  if (!response.ok) throw new Error(`Cannot fetch ${path}: ${response.status}.`);
  const content = await response.text();
  await cache.put(key, content);
  return content;
}

// Returns whether a path is a source file of the language, outside the directories that
// hold dependencies or build output.
function isSkippedCppDirectory(segment) {
  return CPP_SKIPPED_DIRECTORIES.has(segment) || segment.startsWith('build') || segment.startsWith('cmake-build-');
}

function isSourcePath(path, extensions, language) {
  const segments = path.split('/');
  if (segments.some((segment) => SKIPPED_DIRECTORIES.has(segment))) return false;
  // The last segment is the file name, so only the directories are matched.
  if (language === 'cpp' && segments.slice(0, -1).some(isSkippedCppDirectory)) return false;
  if (language === 'typescript' && segments.slice(0, -1).some((segment) => TYPESCRIPT_SKIPPED_DIRECTORIES.has(segment))) return false;
  const name = segments[segments.length - 1];
  // Declaration files and configuration files are not modules.
  if (language === 'typescript' && (/\.d(\.[^.]+)?\.[cm]?ts$/.test(name) || /\.config\.[^.]+$/.test(name))) return false;
  return name.includes('.') && extensions.includes(name.split('.').pop());
}

// Fetches the settings files and detects the language with the rule of the command line,
// which the WebAssembly module implements. Then it fetches the source files of the
// language, with a small number of requests in flight at a time.
async function fetchProjectFiles(repository, sha, paths, cache, token) {
  const settings = {};
  for (const [language, name] of Object.entries(SETTINGS_FILES)) {
    if (paths.includes(name)) settings[language] = await fetchFile(repository, sha, name, cache, token);
  }
  const sharedSettings = paths.includes(SHARED_SETTINGS_FILE)
    ? await fetchFile(repository, sha, SHARED_SETTINGS_FILE, cache, token)
    : undefined;
  const rootFiles = paths.filter((path) => !path.includes('/'));
  await init();
  const language = detect_language(settings.python, settings.rust, sharedSettings, rootFiles);
  const extensions = SOURCE_EXTENSIONS[language];
  const files = [];
  if (settings[language] !== undefined) files.push([SETTINGS_FILES[language], settings[language]]);
  if (sharedSettings !== undefined) files.push([SHARED_SETTINGS_FILE, sharedSettings]);
  // Some projects have their name in a build file, which the project loader reads.
  for (const name of BUILD_FILES[language] || []) {
    if (paths.includes(name)) files.push([name, await fetchFile(repository, sha, name, cache, token)]);
  }
  const sourceStart = files.length;
  const queue = paths.filter((path) => isSourcePath(path, extensions, language));
  const total = queue.length;
  const workers = Array.from({ length: Math.min(FETCH_CONCURRENCY, total) }, async () => {
    while (queue.length > 0) {
      const path = queue.shift();
      files.push([path, await fetchFile(repository, sha, path, cache, token)]);
      setStatus(`Fetching files… ${files.length - sourceStart} of ${total}`);
    }
  });
  await Promise.all(workers);
  return files;
}

// A small promise wrapper for the file cache in IndexedDB.
function openCache() {
  return new Promise((resolve, reject) => {
    const request = indexedDB.open('presmod-viewer', 1);
    request.onupgradeneeded = () => request.result.createObjectStore('files');
    request.onsuccess = () => {
      const database = request.result;
      resolve({
        get: (key) => new Promise((resolveGet, rejectGet) => {
          const getRequest = database.transaction('files', 'readonly').objectStore('files').get(key);
          getRequest.onsuccess = () => resolveGet(getRequest.result);
          getRequest.onerror = () => rejectGet(getRequest.error);
        }),
        put: (key, value) => new Promise((resolvePut, rejectPut) => {
          const putRequest = database.transaction('files', 'readwrite').objectStore('files').put(value, key);
          putRequest.onsuccess = () => resolvePut();
          putRequest.onerror = () => rejectPut(putRequest.error);
        }),
        clear: (prefix) => new Promise((resolveClear, rejectClear) => {
          const clearRequest = database.transaction('files', 'readwrite').objectStore('files').openCursor();
          clearRequest.onsuccess = () => {
            const cursor = clearRequest.result;
            if (cursor) {
              if (cursor.key.startsWith(prefix)) cursor.delete();
              cursor.continue();
            } else {
              resolveClear();
            }
          };
          clearRequest.onerror = () => rejectClear(clearRequest.error);
        }),
      });
    };
    request.onerror = () => reject(request.error);
  });
}

// Injects a rendered poster page into the container. The rendered page is a full HTML
// document, so its styles, scripts and body content are moved into the viewer page.
function injectPage(html, repository) {
  const page = new DOMParser().parseFromString(html, 'text/html');
  document.title = page.title;
  // The elements of the previous page are removed, so that they do not add up.
  for (const old of document.querySelectorAll('[data-presmod-injected]')) old.remove();
  for (const style of page.querySelectorAll('style')) {
    style.dataset.presmodInjected = '';
    document.head.append(style);
  }
  container.replaceChildren(...page.body.childNodes);
  // The report button posts to the local server, which the viewer does not have.
  for (const element of container.querySelectorAll('.report-button, dialog.report-dialog')) element.remove();
  for (const script of page.querySelectorAll('script')) {
    const copy = document.createElement('script');
    copy.dataset.presmodInjected = '';
    // The local server sends events when a file changes. The viewer has no server, so
    // the event source is replaced with an object that ignores listeners.
    copy.textContent = script.textContent.replaceAll("new EventSource('/events')", '({ addEventListener() {} })');
    document.body.append(copy);
  }
  rewriteLinks(repository);
}

// Points the module links of a rendered page, which start at the root of the local
// server, at the viewer URLs of the same repository.
function rewriteLinks(repository) {
  const base = viewerBase(repository);
  for (const link of container.querySelectorAll('a[href^="/"]')) {
    if (!link.getAttribute('href').startsWith('/presmod/')) {
      link.setAttribute('href', `${base}/${link.getAttribute('href').slice(1)}`);
    }
  }
}

// Renders the poster for the target module of the repository, reusing the loaded project.
async function renderTarget(wasmProject, repository, target) {
  const modules = JSON.parse(wasmProject.module_list());
  if (!target) {
    const topPackage = modules.find((module) => module.is_package);
    target = topPackage ? topPackage.module_path : modules[0].module_path;
  }
  const theme = new URLSearchParams(location.search).get('theme')
    || (matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light');
  const html = wasmProject.render_page(target, theme);
  injectPage(html, repository);
  setStatus(`${repository.owner}/${repository.repo}@${repository.ref} · ${target}`);
}

let currentProject = null;
let currentRepository = null;

// Loads the repository into a WASM project, fetching only what the cache does not have.
async function loadRepository(repository) {
  setStatus('Loading…');
  const cache = await openCache();
  const token = localStorage.getItem(tokenKey(repository));
  repository.api = await detectApi(repository, token);
  const { sha, resolvedRef } = await resolveRefAndTarget(repository, token);
  repository.ref = resolvedRef;
  setStatus('Fetching the file tree…');
  const paths = await fetchTree(repository, sha, token);
  setStatus('Fetching the files…');
  const files = await fetchProjectFiles(repository, sha, paths, cache, token);
  setStatus('Rendering…');
  currentProject = new WasmProject(JSON.stringify(files));
  currentRepository = repository;
}

async function openRepository(repository) {
  await loadRepository(repository);
  await renderTarget(currentProject, repository, repository.target);
  refreshButton.hidden = false;
  repoInput.value = `${repository.host}/${repository.owner}/${repository.repo}`;
  history.replaceState(null, '', `${viewerBase(repository)}/${repository.target}`);
}

repoForm.addEventListener('submit', (event) => {
  event.preventDefault();
  const match = repoInput.value.match(/^([^/]+)\/([^/]+)\/([^/]+)$/);
  if (!match) {
    setStatus('Enter a repository as host/owner/repository.');
    return;
  }
  location.search = `?host=${match[1]}&owner=${match[2]}&repo=${match[3]}`;
});

refreshButton.addEventListener('click', async () => {
  const repository = readLocation();
  if (!repository) return;
  const cache = await openCache();
  await cache.clear(`${repository.host}/${repository.owner}/${repository.repo}@`);
  setStatus('Cache cleared. Reloading…');
  location.reload();
});

// Navigates between posters of the same repository without a server round trip, since the
// project stays loaded in memory. The target is the part of the path after the base of the
// repository, so that a ref with slashes does not need a split.
document.addEventListener('click', async (event) => {
  const link = event.target.closest('a[href^="/presmod/"]');
  if (!link || event.metaKey || event.ctrlKey || !currentProject) return;
  event.preventDefault();
  const pathname = new URL(link.href).pathname;
  const base = `${viewerBase(currentRepository)}/`;
  if (!pathname.startsWith(base)) {
    location.href = link.href;
    return;
  }
  history.pushState(null, '', pathname);
  await renderTarget(currentProject, currentRepository, decodeURIComponent(pathname.slice(base.length)));
});

// Renders the page of the history entry without a reload when it belongs to the loaded
// repository, and reloads otherwise.
window.addEventListener('popstate', async () => {
  const base = currentRepository ? `${viewerBase(currentRepository)}/` : null;
  if (base && location.pathname.startsWith(base)) {
    await renderTarget(currentProject, currentRepository, decodeURIComponent(location.pathname.slice(base.length)));
  } else {
    location.reload();
  }
});

const repository = readLocation();
if (repository) {
  openRepository(repository).catch((error) => setStatus(String(error)));
}
