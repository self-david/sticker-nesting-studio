#!/usr/bin/env node
/**
 * Escribe el `latest.json` que consulta el updater de Tauri v2
 * (`plugins.updater.endpoints`) a partir de lo que deja `bun run app:build`.
 *
 * Con `bundle.createUpdaterArtifacts: true` Tauri firma el propio instalador y
 * deja la firma a su lado (`*.msi` + `*.msi.sig`, o `*.exe` + `*.exe.sig`). Este
 * script exige esa firma: un `latest.json` con una firma vacia o de otra clave
 * deja sin actualizaciones a todas las instalaciones repartidas, sin forma de
 * arreglarlo desde la app.
 *
 * Uso:
 *   node scripts/latest-json.mjs [--tag v0.4.2] [--notes "..."] [--out ruta]
 *                                [--repo OWNER/REPO] [--bundle-dir ruta]
 */
import { existsSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { basename, isAbsolute, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const REPO_ROOT = resolve(fileURLToPath(new URL("..", import.meta.url)));
const CONFIG_PATH = join(REPO_ROOT, "src-tauri", "tauri.conf.json");

/** base64 de "untrusted comment:", la cabecera de toda firma minisign. */
const SIGNATURE_MAGIC = "dW50cnVzdGVkIGNvbW1lbnQ6";

/** Instaladores que el updater acepta en Windows, en orden de preferencia. */
const INSTALLERS = [
  { folder: "msi", ext: ".msi" },
  { folder: "nsis", ext: ".exe" },
];

function fail(message) {
  console.error(`latest.json: ${message}`);
  process.exit(1);
}

function parseArgs(argv) {
  const args = {};
  for (let i = 0; i < argv.length; i += 1) {
    const flag = argv[i];
    if (!flag.startsWith("--")) fail(`argumento inesperado: ${flag}`);
    const value = argv[i + 1];
    if (value === undefined || value.startsWith("--")) fail(`--${flag.slice(2)} necesita un valor`);
    args[flag.slice(2)] = value;
    i += 1;
  }
  return args;
}

/**
 * Key ID de una clave o firma minisign. El blob es base64 de un texto cuya
 * primera linea es el comentario y la siguiente el binario: 2 bytes de algoritmo,
 * 8 de key ID y el resto de clave o firma. Comparar los key ID detecta un
 * instalador firmado con otra clave, que ninguna instalacion podria verificar.
 * Se devuelve al reves, como lo escribe el comentario del .pub, para que el
 * mensaje se pueda comparar con esa clave a ojo.
 */
function minisignKeyId(blob, label) {
  const inner = Buffer.from(blob, "base64")
    .toString("utf8")
    .split("\n")
    .map((line) => line.trim())
    .find((line) => line && !line.startsWith("untrusted comment:"));
  if (!inner) fail(`${label} no incluye una clave o firma minisign.`);

  const bytes = Buffer.from(inner, "base64");
  if (bytes.length < 10) fail(`${label} no es una clave o firma minisign valida.`);
  return Buffer.from(bytes.subarray(2, 10)).reverse().toString("hex").toUpperCase();
}

/** GitHub stores release assets with the spaces of the file name as dots. */
function assetName(file) {
  return basename(file).replace(/ /g, ".");
}

function platformFor(file) {
  const name = basename(file).toLowerCase();
  if (/aarch64|arm64/.test(name)) return "windows-aarch64";
  if (/x86_64|x64|amd64/.test(name)) return "windows-x86_64";
  if (/i686|ia32|x86/.test(name)) return "windows-i686";
  return "windows-x86_64";
}

const args = parseArgs(process.argv.slice(2));
const config = JSON.parse(readFileSync(CONFIG_PATH, "utf8"));

const version = config.version;
if (!version) fail("tauri.conf.json no tiene version.");
if (config.bundle?.createUpdaterArtifacts !== true) {
  fail("bundle.createUpdaterArtifacts debe ser true: sin eso el build no firma el instalador.");
}

const tag = (args.tag ?? `v${version}`).replace(/^v?/i, "v");
if (tag.slice(1) !== version) {
  fail(
    `la etiqueta ${tag} no coincide con la version ${version}; sube la version en ` +
      "package.json, src-tauri/Cargo.toml y tauri.conf.json antes de publicar.",
  );
}

const endpoint = config.plugins?.updater?.endpoints?.[0];
const fromEndpoint = endpoint?.match(/github\.com\/([^/]+)\/([^/]+)\/releases\//);
const repo = args.repo ?? (fromEndpoint ? `${fromEndpoint[1]}/${fromEndpoint[2]}` : null);
if (!repo) {
  fail("no se pudo deducir el repositorio del endpoint del updater; pasa --repo OWNER/REPO.");
}

const pubkey = config.plugins?.updater?.pubkey;
if (!pubkey) fail("plugins.updater.pubkey no esta configurado en tauri.conf.json.");
const expectedKeyId = minisignKeyId(pubkey, "plugins.updater.pubkey");

const bundleDir = isAbsolute(args["bundle-dir"] ?? "")
  ? args["bundle-dir"]
  : resolve(REPO_ROOT, args["bundle-dir"] ?? "src-tauri/target/release/bundle");
if (!existsSync(bundleDir)) fail(`no existe ${bundleDir}; compila antes con bun run app:build.`);

// Un instalador y su .sig por plataforma, con el MSI por delante del NSIS.
const picked = new Map();
for (const { folder, ext } of INSTALLERS) {
  const dir = join(bundleDir, folder);
  if (!existsSync(dir)) continue;

  const installers = readdirSync(dir)
    .filter((name) => name.endsWith(ext))
    .map((name) => join(dir, name))
    .sort((a, b) => statSync(b).mtimeMs - statSync(a).mtimeMs);

  for (const installer of installers) {
    const platform = platformFor(installer);
    if (picked.has(platform)) continue;

    const signaturePath = `${installer}.sig`;
    if (!existsSync(signaturePath)) {
      fail(
        `${basename(installer)} no tiene firma (${basename(signaturePath)}); el build no se firmo. ` +
          "Define TAURI_SIGNING_PRIVATE_KEY (y su contrasena) y vuelve a compilar.",
      );
    }

    const signature = readFileSync(signaturePath, "utf8").trim();
    if (!signature.startsWith(SIGNATURE_MAGIC)) {
      fail(`${basename(signaturePath)} no parece una firma minisign valida.`);
    }

    const signatureKeyId = minisignKeyId(signature, basename(signaturePath));
    if (signatureKeyId !== expectedKeyId) {
      fail(
        `${basename(installer)} se firmo con la clave ${signatureKeyId}, pero la app verifica con ` +
          `${expectedKeyId} (plugins.updater.pubkey): esa actualizacion no se podria instalar. ` +
          "Usa la clave privada pareja del pubkey de tauri.conf.json.",
      );
    }

    picked.set(platform, { installer, signature });
  }
}

if (picked.size === 0) {
  fail(
    `no hay instaladores firmados en ${bundleDir}; compila antes con bun run app:build ` +
      "y TAURI_SIGNING_PRIVATE_KEY definida.",
  );
}

const platforms = {};
for (const [platform, { installer, signature }] of [...picked].sort()) {
  platforms[platform] = {
    signature,
    url: `https://github.com/${repo}/releases/download/${tag}/${encodeURIComponent(assetName(installer))}`,
  };
}

const manifest = {
  version,
  pub_date: new Date().toISOString().replace(/\.\d{3}Z$/, "Z"),
  platforms,
};
if (args.notes) manifest.notes = args.notes;

const outPath = isAbsolute(args.out ?? "") ? args.out : resolve(REPO_ROOT, args.out ?? join(bundleDir, "latest.json"));
writeFileSync(outPath, `${JSON.stringify(manifest, null, 2)}\n`);

console.log(`latest.json -> ${outPath}`);
console.log(`version ${version}  release ${tag}  repo ${repo}`);
for (const [platform, entry] of Object.entries(platforms)) {
  console.log(`  ${platform}  ${basename(entry.url)}`);
}
