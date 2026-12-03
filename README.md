# Sticker Nesting Studio

Aplicacion de escritorio para organizar stickers, calcular disposicion y generar hojas de impresion.

## Caracteristicas

- Biblioteca local de stickers con etiquetas y busqueda.
- Organizacion de copias y rotacion en hojas de impresion.
- Generacion y exportacion de hojas PDF.
- Importacion desde archivos o carpetas.
- Integracion opcional con modelos de IA.

## Tecnologias

- Tauri 2
- React 19
- TypeScript
- Vite
- Rust

## Requisitos

- Bun
- Rust y Cargo
- Dependencias de desarrollo de Tauri 2 para Windows

## Desarrollo

Instalar dependencias:

```powershell
bun install
```

Ejecutar la aplicacion en modo desarrollo:

```powershell
bun run app:dev
```

## Comandos

Compilar solo el frontend:

```powershell
bun run build
```

Previsualizar el frontend:

```powershell
bun run preview
```

Crear el instalador de escritorio:

```powershell
bun run app:build
```

## Actualizaciones

La app consulta `latest.json` en la ultima release de GitHub y solo instala un
instalador firmado con la clave de `plugins.updater.pubkey`.

Un tag `vX.Y.Z` lanza `.github/workflows/release.yml`: compila en Windows,
firma el instalador, genera `latest.json` y crea la release. Antes del tag hay que
subir la misma version en `package.json`, `src-tauri/Cargo.toml` y
`src-tauri/tauri.conf.json`.

Secretos del repositorio:

- `TAURI_SIGNING_PRIVATE_KEY`: contenido de `.keys/updater.key` (la clave
  privada, nunca la `.pub`).
- `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`: contrasena de la clave, vacia si se
  genero sin contrasena.

Publicar desde esta maquina:

```powershell
$env:TAURI_SIGNING_PRIVATE_KEY = Get-Content -Raw .keys/updater.key
$env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = ""
bun run app:build
bun run release:latest
```

Despues se suben a la release el `.msi`, su `.msi.sig` y `latest.json`.
`releases/latest` salta las releases marcadas como preliminares: no marcarla
como *prerelease* si se quiere que la app la encuentre.
