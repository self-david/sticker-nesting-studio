import { invoke } from "@tauri-apps/api/core";

/** What Settings shows about the site; the API token never comes back. */
export interface PublishStatus {
  accountId: string;
  project: string;
  domain: string;
  /** True only once the domain is really attached to the Pages project. */
  domainOk: boolean;
  title: string;
  hasToken: boolean;
  siteUrl: string;
  lastUrl: string;
  lastAt: number;
  lastStickers: number;
}

export interface PublishInput {
  accountId: string;
  project: string;
  title: string;
  domain: string;
  /** Empty keeps the token already saved. */
  apiToken: string;
}

export interface PublishReport {
  url: string;
  deploymentId: string;
  pages: number;
  stickers: number;
  images: number;
  files: number;
  bytes: number;
}

export interface DomainReport {
  status: string;
  message: string;
  siteUrl: string;
}

/** One sticker a group link asks for, and how many copies. */
export interface OrderDraftItem {
  stickerId: string;
  name: string;
  qty: number;
}

export interface OrderDraft {
  items: OrderDraftItem[];
  /** Ids in the link that this library no longer has. */
  missing: string[];
}

export function publishStatus(): Promise<PublishStatus> {
  return invoke<PublishStatus>("publish_status");
}

export function publishSave(input: PublishInput): Promise<PublishStatus> {
  return invoke<PublishStatus>("publish_save", { settings: input });
}

/** Opens Cloudflare inside the app, already on the token creation page. */
export function publishOpenCloudflare(): Promise<void> {
  return invoke("publish_open_cloudflare");
}

/** Saves a token captured from that window and fills the Account ID. */
export function publishConnect(token: string): Promise<PublishStatus> {
  return invoke<PublishStatus>("publish_connect", { token });
}

/** Builds the static site (tiny WebP images included) and uploads it. */
export function publishDeploy(): Promise<PublishReport> {
  return invoke<PublishReport>("publish_deploy");
}

/** Builds the site and serves it on a local port for preview. */
export function publishPreview(): Promise<string> {
  return invoke<string>("publish_preview");
}

export interface PublishZone {
  id: string;
  name: string;
}

/** The domains (zones) of the account, to offer them as a list. */
export function publishZones(): Promise<PublishZone[]> {
  return invoke<PublishZone[]>("publish_zones");
}

export function publishDomain(domain: string, zoneId: string): Promise<DomainReport> {
  return invoke<DomainReport>("publish_domain", { domain, zoneId });
}

/** One custom domain already attached to the Pages project. */
export interface PublishDomain {
  name: string;
  status: string;
}

/** The domains the project has, so Settings can offer them as a list. */
export function publishDomains(): Promise<PublishDomain[]> {
  return invoke<PublishDomain[]>("publish_domains");
}

/** Uses one of those domains; an empty name goes back to `pages.dev`. */
export function publishDomainUse(domain: string): Promise<DomainReport> {
  return invoke<DomainReport>("publish_domain_use", { domain });
}

/** Re-reads the saved domain: once Cloudflare activates it, the site uses it. */
export function publishDomainCheck(): Promise<DomainReport> {
  return invoke<DomainReport>("publish_domain_check");
}

/** Turns a group link from the site into stickers and quantities. */
export function publishOrderLink(text: string): Promise<OrderDraft> {
  return invoke<OrderDraft>("publish_order_link", { text });
}
