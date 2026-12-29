/**
 * Launchpad (roadmap 4.5, issue #793).
 *
 * One inbox for the reviews waiting for the user and their own requests with
 * failing checks, from every connected hosting account. Needs no repository to
 * be open, and asks the providers directly.
 */
import { LitElement, html, css, nothing } from 'lit';
import { customElement, property, state } from 'lit/decorators.js';
import { sharedStyles, buttonStyles } from '../../styles/shared-styles.ts';
import {
  groupInboxStacks,
  LAUNCHPAD_PROVIDER_NAMES,
  launchpadScopeOf,
  listLaunchpadSources,
  loadLaunchpadSource,
  matchesOpenRepository,
  mergeInbox,
  type InboxItem,
  type LaunchpadEntry,
  type LaunchpadOutcome,
  type LaunchpadSource,
} from '../../services/launchpad.service.ts';
import { repositoryStore, type OpenRepository } from '../../stores/repository.store.ts';
import { settingsStore } from '../../stores/settings.store.ts';
import { openExternalUrl } from '../../utils/external-link.ts';
import { formatRelativeTime } from '../../utils/format.ts';

type Filter = 'all' | 'reviews' | 'mine' | 'checks';

const FILTERS: Record<Filter, { label: string; keep: (item: InboxItem) => boolean }> = {
  all: { label: 'All', keep: () => true },
  reviews: { label: 'Review requests', keep: (item) => item.reviewRequested },
  mine: { label: 'Authored', keep: (item) => Boolean(item.authoredByMe) },
  checks: { label: 'Failing checks', keep: (item) => item.failingChecks.length > 0 },
};

/** Check buttons shown per item; the request itself lists the rest. */
const MAX_CHECKS = 3;

@customElement('gn-launchpad-dialog')
export class GnLaunchpadDialog extends LitElement {
  static styles = [
    sharedStyles,
    buttonStyles,
    css`
      :host {
        display: flex;
        flex-direction: column;
        box-sizing: border-box;
        width: 100%;
        height: 100%;
        overflow: hidden;
        background: var(--color-bg-primary);
      }
      .header-actions {
        display: flex;
        align-items: center;
        gap: 8px;
        margin-left: auto;
        flex-shrink: 0;
      }
      .refresh-btn {
        display: inline-flex;
        align-items: center;
        gap: 6px;
        height: 30px;
        padding: 0 12px;
        font-size: var(--font-size-xs);
        font-weight: var(--font-weight-semibold);
        border-radius: 7px;
      }
      .refresh-btn svg {
        width: 13px;
        height: 13px;
        flex-shrink: 0;
      }
      .refresh-btn.spinning svg {
        animation: lp-spin 0.9s linear infinite;
      }
      @keyframes lp-spin {
        from { transform: rotate(0deg); }
        to { transform: rotate(360deg); }
      }
      .content {
        flex: 1;
        min-height: 0;
        display: flex;
        flex-direction: column;
        overflow: hidden;
      }
      .controls-bar {
        display: flex;
        flex-direction: column;
        gap: 8px;
        padding: 10px 18px 9px;
        border-bottom: 1px solid var(--color-border);
        background:
          radial-gradient(540px 120px at 0% 0%, rgba(56, 189, 248, 0.11), transparent 70%),
          radial-gradient(360px 100px at 24% 0%, rgba(45, 212, 191, 0.06), transparent 72%),
          linear-gradient(180deg, var(--color-bg-secondary) 0%, var(--color-bg-primary) 100%);
        flex-shrink: 0;
      }
      .stat-grid {
        display: grid;
        grid-template-columns: repeat(4, minmax(0, 1fr));
        gap: 8px;
      }
      @media (max-width: 720px) {
        .stat-grid {
          grid-template-columns: repeat(2, minmax(0, 1fr));
        }
      }
      .stat-card {
        position: relative;
        display: flex;
        flex-direction: row;
        align-items: baseline;
        justify-content: space-between;
        gap: 8px;
        padding: 7px 12px;
        border: 1px solid var(--color-border);
        border-radius: 8px;
        background: var(--color-bg-secondary);
        color: var(--color-text-secondary);
        text-align: left;
        cursor: pointer;
        overflow: hidden;
        transition: transform 120ms ease, background 140ms ease, border-color 140ms ease, box-shadow 140ms ease;
      }
      .stat-card::before {
        content: '';
        position: absolute;
        inset: 0 0 auto 0;
        height: 2px;
        background: var(--stat-accent, var(--color-primary));
        opacity: 0.25;
        transition: opacity 140ms ease;
      }
      .stat-card[data-filter='all'] {
        --stat-accent: #38bdf8;
      }
      .stat-card[data-filter='reviews'] {
        --stat-accent: #60a5fa;
      }
      .stat-card[data-filter='mine'] {
        --stat-accent: #34d399;
      }
      .stat-card[data-filter='checks'] {
        --stat-accent: #f87171;
      }
      .stat-card:hover {
        background: var(--color-bg-hover);
        border-color: color-mix(in srgb, var(--stat-accent) 45%, var(--color-border));
        transform: translateY(-1px);
      }
      .stat-card:hover::before {
        opacity: 0.7;
      }
      .stat-card:focus {
        outline: none;
      }
      .stat-card:focus-visible {
        outline: 2px solid var(--stat-accent);
        outline-offset: 2px;
      }
      .stat-card[aria-pressed='true'] {
        background: color-mix(in srgb, var(--stat-accent) 12%, var(--color-bg-secondary));
        border-color: color-mix(in srgb, var(--stat-accent) 65%, var(--color-border));
        box-shadow: 0 4px 16px -6px color-mix(in srgb, var(--stat-accent) 45%, transparent);
        color: var(--color-text-primary);
      }
      .stat-card[aria-pressed='true']::before {
        opacity: 1;
      }
      .stat-label {
        font-size: 11.5px;
        font-weight: var(--font-weight-medium);
        color: var(--color-text-secondary);
        letter-spacing: 0.01em;
      }
      .stat-card[aria-pressed='true'] .stat-label {
        color: var(--color-text-primary);
      }
      .stat-value {
        font-size: 17px;
        font-weight: 700;
        line-height: 1;
        letter-spacing: -0.02em;
        font-variant-numeric: tabular-nums;
        color: var(--color-text-primary);
      }
      .stat-card[aria-pressed='true'] .stat-value {
        color: var(--stat-accent);
      }
      .stat-value.zero {
        color: var(--color-text-muted);
        opacity: 0.55;
      }
      .toolbar {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        justify-content: space-between;
        gap: 8px 12px;
      }
      .search-box {
        position: relative;
        flex: 1 1 220px;
        max-width: 380px;
        display: flex;
        align-items: center;
      }
      .search-box svg {
        position: absolute;
        left: 10px;
        width: 14px;
        height: 14px;
        color: var(--color-text-muted);
        pointer-events: none;
      }
      .search-input {
        width: 100%;
        height: 30px;
        padding: 0 28px 0 30px;
        border: 1px solid var(--color-border);
        border-radius: 7px;
        background: var(--color-bg-secondary);
        color: var(--color-text-primary);
        font-size: var(--font-size-xs);
        transition: border-color 120ms ease, box-shadow 120ms ease;
      }
      .search-input::placeholder {
        color: var(--color-text-muted);
      }
      .search-input:focus {
        outline: none;
        border-color: var(--color-primary);
        box-shadow: 0 0 0 2px color-mix(in srgb, var(--color-primary) 22%, transparent);
      }
      .search-clear {
        position: absolute;
        right: 6px;
        display: inline-flex;
        align-items: center;
        justify-content: center;
        width: 18px;
        height: 18px;
        padding: 0;
        border: none;
        border-radius: 50%;
        background: transparent;
        color: var(--color-text-muted);
        font-size: 13px;
        cursor: pointer;
      }
      .search-clear:hover {
        background: var(--color-bg-hover);
        color: var(--color-text-primary);
      }
      .toggle-group {
        display: inline-flex;
        flex-wrap: wrap;
        align-items: center;
        gap: 6px;
      }
      .filter:not(.stat-card) {
        display: inline-flex;
        align-items: center;
        gap: 6px;
        padding: 5px 12px;
        border: 1px solid var(--color-border);
        border-radius: 999px;
        background: var(--color-bg-secondary);
        color: var(--color-text-secondary);
        font-size: var(--font-size-xs);
        font-weight: var(--font-weight-medium);
        cursor: pointer;
        transition: background 120ms ease, color 120ms ease, border-color 120ms ease;
      }
      .filter:not(.stat-card):hover {
        background: var(--color-bg-hover);
        color: var(--color-text-primary);
      }
      .filter:not(.stat-card):focus {
        outline: none;
      }
      .filter:not(.stat-card):focus-visible {
        outline: 2px solid var(--color-primary);
        outline-offset: 2px;
      }
      .filter:not(.stat-card)[aria-pressed='true'] {
        background: color-mix(in srgb, var(--color-primary) 16%, var(--color-bg-secondary));
        border-color: color-mix(in srgb, var(--color-primary) 55%, var(--color-border));
        color: var(--color-text-primary);
      }
      .toggle-dot {
        width: 7px;
        height: 7px;
        border-radius: 50%;
        background: var(--color-text-muted);
        opacity: 0.4;
        transition: background 120ms ease, opacity 120ms ease, box-shadow 120ms ease;
      }
      .toggle-chip[aria-pressed='true'] .toggle-dot {
        background: #38bdf8;
        opacity: 1;
        box-shadow: 0 0 8px rgba(56, 189, 248, 0.75);
      }
      .scope-bar {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        gap: 6px;
      }
      .scope-label {
        font-size: 10.5px;
        font-weight: 600;
        text-transform: uppercase;
        letter-spacing: 0.06em;
        color: var(--color-text-muted);
        margin-right: 2px;
      }
      .scope-pill {
        padding: 3px 11px;
        border: 1px solid var(--color-border);
        border-radius: 999px;
        background: var(--color-bg-secondary);
        color: var(--color-text-secondary);
        font-size: var(--font-size-xs);
        font-weight: var(--font-weight-medium);
        cursor: pointer;
        transition: background 120ms ease, color 120ms ease, border-color 120ms ease;
      }
      .scope-pill:hover {
        background: var(--color-bg-hover);
        color: var(--color-text-primary);
      }
      .scope-pill[aria-pressed='true'] {
        background: color-mix(in srgb, #38bdf8 18%, var(--color-bg-secondary));
        border-color: #38bdf8;
        color: var(--color-text-primary);
      }
      .scope-clear {
        padding: 2px 8px;
        border: none;
        background: none;
        color: var(--color-text-muted);
        font-size: var(--font-size-xs);
        cursor: pointer;
        text-decoration: underline;
      }
      .scope-clear:hover {
        color: var(--color-text-primary);
      }
      .notice {
        display: flex;
        align-items: center;
        gap: var(--spacing-sm);
        padding: 8px 12px;
        border: 1px solid color-mix(in srgb, var(--color-warning) 55%, var(--color-border));
        border-radius: 8px;
        background: color-mix(in srgb, var(--color-warning) 8%, var(--color-bg-secondary));
        font-size: var(--font-size-xs);
        color: var(--color-text-secondary);
      }
      .notice span {
        flex: 1;
        min-width: 0;
        overflow-wrap: anywhere;
      }
      .notices {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-xs);
        max-height: 30%;
        overflow-y: auto;
        flex-shrink: 0;
      }
      .notices:not(:empty) {
        padding: 10px 24px 0;
      }
      .loading, [data-refresh-time] {
        font-size: var(--font-size-xs);
        color: var(--color-text-muted);
        white-space: nowrap;
      }
      .loading-banner {
        display: flex;
        align-items: center;
        gap: 8px;
        padding: 8px 24px;
        border-bottom: 1px solid var(--color-border);
        background: var(--color-bg-secondary);
        font-size: var(--font-size-xs);
        color: var(--color-text-muted);
        flex-shrink: 0;
      }
      .list {
        flex: 1;
        min-height: 0;
        overflow-y: auto;
        margin: 0;
        padding: 14px 24px 24px;
        list-style: none;
        display: flex;
        flex-direction: column;
        gap: 8px;
      }
      .item {
        position: relative;
        display: flex;
        align-items: center;
        gap: 14px;
        flex-shrink: 0;
        padding: 13px 16px;
        border: 1px solid var(--color-border);
        border-radius: 10px;
        background: var(--color-bg-secondary);
        transition: transform 120ms ease, background 140ms ease, border-color 140ms ease, box-shadow 140ms ease;
      }
      .item:hover {
        background: color-mix(in srgb, var(--color-bg-hover) 65%, var(--color-bg-secondary));
        border-color: color-mix(in srgb, var(--color-primary) 42%, var(--color-border));
        box-shadow: 0 6px 20px -10px rgba(0, 0, 0, 0.55);
        transform: translateY(-1px);
      }
      .item.is-review {
        border-left: 3px solid #60a5fa;
      }
      .item.is-mine {
        border-left: 3px solid #34d399;
      }
      .item.is-failing {
        border-left: 3px solid var(--color-error);
        background: color-mix(in srgb, var(--color-error) 5%, var(--color-bg-secondary));
      }
      .provider-badge {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        width: 36px;
        height: 36px;
        border-radius: 9px;
        background: var(--color-bg-primary);
        border: 1px solid var(--color-border);
        color: var(--color-text-secondary);
        flex-shrink: 0;
      }
      .provider-badge svg {
        width: 18px;
        height: 18px;
      }
      .provider-badge[data-provider='github'] {
        color: #f0f6fc;
        background: rgba(240, 246, 252, 0.06);
        border-color: rgba(240, 246, 252, 0.14);
      }
      .provider-badge[data-provider='azure-devops'] {
        color: #38bdf8;
        background: rgba(56, 189, 248, 0.11);
        border-color: rgba(56, 189, 248, 0.28);
      }
      .provider-badge[data-provider='gitlab'] {
        color: #fb923c;
        background: rgba(251, 146, 60, 0.11);
        border-color: rgba(251, 146, 60, 0.28);
      }
      .provider-badge[data-provider='bitbucket'] {
        color: #60a5fa;
        background: rgba(96, 165, 250, 0.11);
        border-color: rgba(96, 165, 250, 0.28);
      }
      .item-main {
        flex: 1;
        min-width: 0;
        display: flex;
        flex-direction: column;
        gap: 6px;
      }
      .title-row {
        display: flex;
        align-items: center;
        flex-wrap: wrap;
        gap: 8px;
        min-width: 0;
      }
      .title-link {
        padding: 0;
        border: none;
        background: none;
        text-align: left;
        cursor: pointer;
        max-width: 100%;
      }
      .title-link:focus {
        outline: none;
      }
      .title-link:focus-visible {
        outline: 2px solid var(--color-primary);
        outline-offset: 2px;
        border-radius: 3px;
      }
      .title {
        font-size: 14px;
        font-weight: 600;
        letter-spacing: -0.01em;
        color: var(--color-text-primary);
        line-height: 1.35;
        overflow-wrap: anywhere;
      }
      .title-link:hover .title {
        color: #7dd3fc;
      }
      .status-pill {
        display: inline-flex;
        align-items: center;
        gap: 4px;
        padding: 2px 8px;
        border-radius: 999px;
        font-size: 10.5px;
        font-weight: 600;
        letter-spacing: 0.02em;
        white-space: nowrap;
      }
      .status-pill.review {
        background: rgba(96, 165, 250, 0.16);
        color: #93c5fd;
        border: 1px solid rgba(96, 165, 250, 0.35);
      }
      .status-pill.mine {
        background: rgba(52, 211, 153, 0.13);
        color: #6ee7b7;
        border: 1px solid rgba(52, 211, 153, 0.3);
      }
      .status-pill.failing {
        background: rgba(248, 113, 113, 0.16);
        color: #fca5a5;
        border: 1px solid rgba(248, 113, 113, 0.38);
      }
      .status-pill.draft {
        background: var(--color-bg-tertiary);
        color: var(--color-text-muted);
        border: 1px solid var(--color-border);
      }
      .meta {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        gap: 5px 8px;
        font-size: 11.5px;
        color: var(--color-text-muted);
      }
      .meta-dot {
        opacity: 0.4;
        user-select: none;
      }
      .provider {
        font-weight: 600;
        color: var(--color-text-secondary);
      }
      .repository {
        display: inline-flex;
        align-items: center;
        padding: 1px 7px;
        border-radius: 5px;
        background: var(--color-bg-primary);
        border: 1px solid var(--color-border);
        font-family: var(--font-family-mono);
        font-size: 11px;
        color: var(--color-text-primary);
      }
      .author-chip {
        display: inline-flex;
        align-items: center;
        gap: 5px;
        color: var(--color-text-secondary);
      }
      .author-avatar {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        width: 16px;
        height: 16px;
        border-radius: 50%;
        background: color-mix(in srgb, var(--color-primary) 22%, var(--color-bg-tertiary));
        color: var(--color-text-primary);
        font-size: 9px;
        font-weight: 700;
        text-transform: uppercase;
      }
      .accounts {
        opacity: 0.78;
      }
      .checks-row {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        gap: 6px;
        margin-top: 2px;
        font-size: var(--font-size-xs);
        color: var(--color-text-muted);
      }
      .actions {
        display: flex;
        align-items: center;
        gap: var(--spacing-xs);
        flex-shrink: 0;
        margin-left: 8px;
      }
      .open-btn {
        display: inline-flex;
        align-items: center;
        gap: 6px;
        height: 32px;
        padding: 0 13px;
        font-size: var(--font-size-xs);
        font-weight: 600;
        border-radius: 7px;
        white-space: nowrap;
        transition: background 120ms ease, border-color 120ms ease, color 120ms ease;
      }
      .item:hover .open-btn.btn-secondary {
        border-color: color-mix(in srgb, var(--color-primary) 50%, var(--color-border));
        color: var(--color-text-primary);
      }
      .open-btn:focus {
        outline: none;
      }
      .open-btn:focus-visible {
        outline: 2px solid var(--color-primary);
        outline-offset: 2px;
      }
      .open-btn svg {
        width: 12px;
        height: 12px;
        opacity: 0.85;
      }
      .check-btn {
        max-width: 260px;
        padding: 3px 9px;
        font-size: 11px;
        font-weight: 600;
        border-radius: 6px;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        color: #fca5a5;
        border-color: rgba(248, 113, 113, 0.38);
        background: rgba(248, 113, 113, 0.12);
      }
      .check-btn:hover {
        background: rgba(248, 113, 113, 0.22);
      }
      .stack-group {
        flex-shrink: 0;
        border: 1px solid color-mix(in srgb, #38bdf8 34%, var(--color-border));
        border-radius: 12px;
        background:
          linear-gradient(180deg, rgba(56, 189, 248, 0.08) 0%, rgba(56, 189, 248, 0.01) 56px, var(--color-bg-secondary) 56px);
        overflow: hidden;
      }
      .stack-header {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        gap: 8px;
        padding: 10px 16px;
        border-bottom: 1px solid color-mix(in srgb, #38bdf8 22%, var(--color-border));
        font-size: var(--font-size-xs);
      }
      .stack-tag {
        display: inline-flex;
        align-items: center;
        gap: 5px;
        padding: 2px 8px;
        border-radius: 999px;
        background: rgba(56, 189, 248, 0.16);
        border: 1px solid rgba(56, 189, 248, 0.4);
        color: #7dd3fc;
        font-size: 10.5px;
        font-weight: 700;
        text-transform: uppercase;
        letter-spacing: 0.04em;
      }
      .stack-tag svg {
        width: 12px;
        height: 12px;
      }
      .stack-base-branch {
        font-family: var(--font-family-mono);
        font-size: 11px;
        color: var(--color-text-muted);
      }
      .stack-count {
        margin-left: auto;
        font-size: 11px;
        font-weight: 600;
        color: var(--color-text-secondary);
        font-variant-numeric: tabular-nums;
      }
      .stack-items {
        list-style: none;
        margin: 0;
        padding: 6px 10px 10px;
        display: flex;
        flex-direction: column;
        gap: 4px;
      }
      .stack-items .item {
        border-color: transparent;
        background: transparent;
        padding: 10px 12px 10px 8px;
      }
      .stack-items .item:hover {
        background: color-mix(in srgb, var(--color-bg-hover) 70%, transparent);
        border-color: var(--color-border);
        transform: none;
        box-shadow: none;
      }
      .stack-rail {
        position: relative;
        display: flex;
        flex-direction: column;
        align-items: center;
        justify-content: center;
        width: 26px;
        align-self: stretch;
        flex-shrink: 0;
      }
      .stack-rail::before,
      .stack-rail::after {
        content: '';
        position: absolute;
        left: 50%;
        width: 2px;
        transform: translateX(-50%);
        background: rgba(56, 189, 248, 0.42);
      }
      .stack-rail::before {
        top: -10px;
        bottom: 50%;
      }
      .stack-rail::after {
        top: 50%;
        bottom: -10px;
      }
      .stack-rail.is-first::before {
        display: none;
      }
      .stack-rail.is-last::after {
        display: none;
      }
      .stack-step {
        position: relative;
        z-index: 1;
        display: inline-flex;
        align-items: center;
        justify-content: center;
        width: 20px;
        height: 20px;
        border-radius: 50%;
        background: var(--color-bg-primary);
        border: 2px solid #38bdf8;
        color: #7dd3fc;
        font-size: 10px;
        font-weight: 700;
        font-variant-numeric: tabular-nums;
      }
      .branch-chip {
        display: inline-flex;
        align-items: center;
        gap: 4px;
        padding: 1px 6px;
        border-radius: 5px;
        background: rgba(56, 189, 248, 0.08);
        border: 1px solid rgba(56, 189, 248, 0.22);
        font-family: var(--font-family-mono);
        font-size: 10.5px;
        color: #bae6fd;
        max-width: 240px;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
      }
      .empty {
        flex: 1;
        display: flex;
        flex-direction: column;
        align-items: center;
        justify-content: center;
        gap: var(--spacing-md);
        text-align: center;
        font-size: var(--font-size-sm);
        color: var(--color-text-muted);
      }

      .tornado-spinner {
        display: inline-block;
        width: 22px;
        height: 22px;
        flex-shrink: 0;
        overflow: visible;
      }

      .tornado-spinner-lg {
        width: 80px;
        height: 80px;
        filter: drop-shadow(0 0 14px rgba(34, 211, 238, 0.32));
      }

      .tornado-tier-1 {
        animation: tornado-twist 1.5s ease-in-out infinite;
        transform-origin: 50px 26px;
      }

      .tornado-tier-2 {
        animation: tornado-twist 1.5s ease-in-out -0.25s infinite;
        transform-origin: 50px 46px;
      }

      .tornado-tier-3 {
        animation: tornado-twist 1.5s ease-in-out -0.5s infinite;
        transform-origin: 50px 64px;
      }

      .tornado-tier-4 {
        animation: tornado-twist 1.5s ease-in-out -0.75s infinite;
        transform-origin: 50px 80px;
      }

      .tornado-rim-glint {
        stroke-dasharray: 28 70;
        animation: tornado-glint 1.2s linear infinite;
      }

      .tornado-spark {
        animation: tornado-sparkle 1.8s ease-in-out infinite;
      }

      .tornado-spark-2 {
        animation-delay: -0.6s;
      }

      .tornado-spark-3 {
        animation-delay: -1.2s;
      }

      .loading {
        display: flex;
        align-items: center;
        gap: var(--spacing-xs);
      }

      @keyframes tornado-twist {
        0%,
        100% {
          transform: translateX(-2px) scaleX(0.97);
        }
        50% {
          transform: translateX(2px) scaleX(1.03);
        }
      }

      @keyframes tornado-glint {
        from {
          stroke-dashoffset: 98;
        }
        to {
          stroke-dashoffset: 0;
        }
      }

      @keyframes tornado-sparkle {
        0%,
        100% {
          opacity: 0.35;
        }
        50% {
          opacity: 1;
        }
      }

      @media (prefers-reduced-motion: reduce) {
        .refresh-btn.spinning svg,
        .tornado-tier-1,
        .tornado-tier-2,
        .tornado-tier-3,
        .tornado-tier-4,
        .tornado-rim-glint,
        .tornado-spark {
          animation: none;
        }
      }
    `,
  ];

  @property({ type: Boolean, reflect: true }) open = false;

  @state() private sources: LaunchpadSource[] = [];
  @state() private listing = false;
  @state() private refreshedAt: Date | null = null;
  @state() private listError: string | null = null;
  @state() private filter: Filter = 'all';
  @state() private query = '';
  /** The last answer of each account; kept on screen while it is asked again. */
  @state() private outcomes: ReadonlyMap<string, LaunchpadOutcome> = new Map();
  @state() private pending: ReadonlySet<string> = new Set();
  @state() private directReviewsOnly = settingsStore.getState().launchpadDirectReviewsOnly;
  @state() private openReposOnly = settingsStore.getState().launchpadOpenReposOnly;
  @state() private selectedScopes: readonly string[] = settingsStore.getState().launchpadSelectedScopes;
  @state() private openRepositories: readonly OpenRepository[] = repositoryStore.getState().openRepositories;

  /** Answers to anything but the latest run are dropped. */
  private run = 0;
  private unsubscribeSettings?: () => void;
  private unsubscribeRepos?: () => void;

  override connectedCallback(): void {
    super.connectedCallback();
    const s = settingsStore.getState();
    this.directReviewsOnly = s.launchpadDirectReviewsOnly;
    this.openReposOnly = s.launchpadOpenReposOnly;
    this.selectedScopes = s.launchpadSelectedScopes;
    this.openRepositories = repositoryStore.getState().openRepositories;

    this.unsubscribeSettings = settingsStore.subscribe((state) => {
      const directChanged = state.launchpadDirectReviewsOnly !== this.directReviewsOnly;
      this.directReviewsOnly = state.launchpadDirectReviewsOnly;
      this.openReposOnly = state.launchpadOpenReposOnly;
      this.selectedScopes = state.launchpadSelectedScopes;
      if (directChanged && this.open) {
        void this.refresh();
      }
    });
    this.unsubscribeRepos = repositoryStore.subscribe((state) => {
      this.openRepositories = state.openRepositories;
    });
  }

  override disconnectedCallback(): void {
    super.disconnectedCallback();
    this.unsubscribeSettings?.();
    this.unsubscribeSettings = undefined;
    this.unsubscribeRepos?.();
    this.unsubscribeRepos = undefined;
  }

  override willUpdate(changed: Map<string, unknown>): void {
    if (!changed.has('open')) return;
    // Closing cancels; opening starts over, as accounts may have changed
    this.run++;
    this.sources = [];
    this.outcomes = new Map();
    this.pending = new Set();
    this.listError = null;
    this.listing = this.open;
    this.refreshedAt = null;
    if (this.open) {
      this.filter = 'all';
      this.query = '';
    }
  }

  override updated(changed: Map<string, unknown>): void {
    if (changed.has('open') && this.open) void this.refresh();
  }

  close(): void {
    this.open = false;
    this.dispatchEvent(new CustomEvent('close', { bubbles: true, composed: true }));
  }

  private async refresh(): Promise<void> {
    const run = ++this.run;
    this.listing = true;
    this.listError = null;
    this.pending = new Set();
    try {
      const sources = await listLaunchpadSources();
      if (run !== this.run) return;
      this.sources = sources;
      this.outcomes = new Map(
        [...this.outcomes].filter(([id]) => sources.some((s) => s.id === id)),
      );
    } catch (e) {
      if (run !== this.run) return;
      this.listError = e instanceof Error ? e.message : String(e);
      return;
    } finally {
      if (run === this.run) this.listing = false;
    }
    for (const source of this.sources) void this.load(source, run);
  }

  private async load(source: LaunchpadSource, run = this.run): Promise<void> {
    if (this.pending.has(source.id)) return;
    this.pending = new Set([...this.pending, source.id]);
    const outcome = await loadLaunchpadSource(source, {
      directReviewsOnly: this.directReviewsOnly,
      projects: this.selectedScopes.length > 0 ? this.selectedScopes : undefined,
    });
    if (run !== this.run) return;
    this.outcomes = new Map([...this.outcomes, [source.id, outcome]]);
    this.pending = new Set([...this.pending].filter((id) => id !== source.id));
    if (this.pending.size === 0 && !this.listError) this.refreshedAt = new Date();
  }

  private toggleScope(scope: string): void {
    const hadScopes = this.selectedScopes.length > 0;
    const next = this.selectedScopes.includes(scope)
      ? this.selectedScopes.filter((s) => s !== scope)
      : [...this.selectedScopes, scope];
    settingsStore.getState().setLaunchpadSelectedScopes(next);
    // If we previously fetched only a subset of ADO projects and just cleared
    // the filter, refresh so all projects are loaded again.
    if (hadScopes && next.length === 0 && this.sources.some((s) => s.provider === 'azure-devops')) {
      void this.refresh();
    }
  }

  private clearSelectedScopes(): void {
    const hadScopes = this.selectedScopes.length > 0;
    settingsStore.getState().setLaunchpadSelectedScopes([]);
    if (hadScopes && this.sources.some((s) => s.provider === 'azure-devops')) {
      void this.refresh();
    }
  }

  private clearScopeFilters(): void {
    const hadScopes = this.selectedScopes.length > 0;
    settingsStore.getState().setLaunchpadSelectedScopes([]);
    settingsStore.getState().setLaunchpadOpenReposOnly(false);
    if (hadScopes && this.sources.some((s) => s.provider === 'azure-devops')) {
      void this.refresh();
    }
  }

  private connectAccounts(): void {
    this.close();
    this.dispatchEvent(
      new CustomEvent('open-profile-manager', { bubbles: true, composed: true }),
    );
  }

  private sourceName(source: LaunchpadSource): string {
    const provider = LAUNCHPAD_PROVIDER_NAMES[source.provider];
    return source.label.includes(provider) ? source.label : `${provider} (${source.label})`;
  }

  private renderNotice(source: LaunchpadSource) {
    const outcome = this.outcomes.get(source.id);
    if (!outcome) return nothing;
    const name = this.sourceName(source);
    let message: string;
    let connect = false;
    switch (outcome.status) {
      case 'ready':
        if (outcome.warnings.length === 0) return nothing;
        message = `${name} is incomplete. ${outcome.warnings.join(' ')}`;
        break;
      case 'disconnected':
        message = `${name} is not signed in, or its sign-in has expired.`;
        connect = true;
        break;
      case 'blocked':
        message = `${name} was not contacted: offline mode or the remote allowlist does not permit it.`;
        break;
      case 'error':
        message = `${name} could not be read: ${outcome.message}`;
        break;
    }
    return html`
      <div class="notice" role="status" data-source=${source.id} data-status=${outcome.status}>
        <span>${message}</span>
        ${connect
          ? html`<button class="btn btn-secondary" @click=${() => this.connectAccounts()}>Accounts…</button>`
          : nothing}
        <button
          class="btn btn-secondary retry-btn"
          aria-label="Retry ${name}"
          ?disabled=${this.pending.has(source.id)}
          @click=${() => void this.load(source)}
        >Retry</button>
      </div>
    `;
  }

  private renderProviderIcon(provider: InboxItem['provider']) {
    switch (provider) {
      case 'github':
        return html`<svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
          <path d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27.68 0 1.36.09 2 .27 1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.013 8.013 0 0016 8c0-4.42-3.58-8-8-8z"/>
        </svg>`;
      case 'azure-devops':
        return html`<svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
          <path d="M15 3.622v8.512L11.5 15l-5.425-1.975v1.958L3.004 10.97l8.951.7V4.005L15 3.622zm-2.984.428L6.994 1v2.001L2.382 4.356 1 6.13v4.029l1.978.873V5.869l9.038-1.818z"/>
        </svg>`;
      case 'gitlab':
        return html`<svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
          <path d="M15.97 9.058l-.895-2.756L13.3.842a.37.37 0 00-.702 0L10.82 6.302H5.18L3.402.842a.37.37 0 00-.702 0L.925 6.302.03 9.058a.74.74 0 00.269.826L8 15.478l7.701-5.594a.74.74 0 00.269-.826z"/>
        </svg>`;
      case 'bitbucket':
        return html`<svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
          <path d="M.778 1.213a.768.768 0 00-.768.892l2.17 13.095a1.045 1.045 0 001.024.875h9.723a.768.768 0 00.768-.646l2.17-13.324a.768.768 0 00-.768-.892H.778zM9.8 11.09H6.245L5.29 6.085h5.442L9.8 11.09z"/>
        </svg>`;
    }
  }

  private authorInitials(author: string): string {
    const parts = author.trim().split(/\s+/).filter(Boolean);
    if (parts.length === 0) return '?';
    if (parts.length === 1) return parts[0].slice(0, 2);
    return `${parts[0][0]}${parts[parts.length - 1][0]}`;
  }

  private renderItem(
    item: InboxItem,
    stackPos?: { index: number; total: number },
  ) {
    const time = Date.parse(item.updatedAt);
    const rest = item.failingChecks.length - MAX_CHECKS;
    const itemClass = [
      'item',
      item.failingChecks.length > 0
        ? 'is-failing'
        : item.reviewRequested
          ? 'is-review'
          : item.authoredByMe
            ? 'is-mine'
            : '',
    ]
      .filter(Boolean)
      .join(' ');
    return html`
      <li class=${itemClass} data-url=${item.url}>
        ${stackPos
          ? html`<span
              class="stack-rail ${stackPos.index === 0 ? 'is-first' : ''} ${stackPos.index === stackPos.total - 1 ? 'is-last' : ''}"
              aria-hidden="true"
            >
              <span class="stack-step">${stackPos.index + 1}</span>
            </span>`
          : html`<span class="provider-badge" data-provider=${item.provider} title=${LAUNCHPAD_PROVIDER_NAMES[item.provider]}>
              ${this.renderProviderIcon(item.provider)}
            </span>`}
        <div class="item-main">
          <div class="title-row">
            <button
              class="title-link"
              type="button"
              @click=${() => void openExternalUrl(item.url)}
            >
              <span class="title">${item.title}</span>
            </button>
            ${item.failingChecks.length > 0
              ? html`<span class="status-pill failing">${item.failingChecks.length} failing</span>`
              : nothing}
            ${item.reviewRequested ? html`<span class="status-pill review">Review</span>` : nothing}
            ${item.authoredByMe ? html`<span class="status-pill mine">Authored</span>` : nothing}
            ${item.draft ? html`<span class="status-pill draft">Draft</span>` : nothing}
          </div>
          <div class="meta">
            <span class="provider">${LAUNCHPAD_PROVIDER_NAMES[item.provider]}</span>
            <span class="repository">${item.repository} ${item.provider === 'gitlab' ? '!' : '#'}${item.number}</span>
            ${stackPos && item.headRef
              ? html`<span class="branch-chip" title="${item.headRef} → ${item.baseRef ?? ''}">${item.headRef}</span>`
              : nothing}
            ${item.author
              ? html`<span class="author-chip">
                  <span class="author-avatar" aria-hidden="true">${this.authorInitials(item.author)}</span>
                  <span>by ${item.author}</span>
                </span>`
              : nothing}
            ${Number.isNaN(time)
              ? nothing
              : html`<span class="meta-dot" aria-hidden="true">·</span><span>${formatRelativeTime(time / 1000)}</span>`}
            <span class="meta-dot" aria-hidden="true">·</span>
            <span class="accounts">via ${item.accounts.join(', ')}</span>
          </div>
          ${item.failingChecks.length > 0
            ? html`<div class="checks-row">
                ${item.failingChecks.slice(0, MAX_CHECKS).map(
                  (check) => html`<button
                    class="btn btn-secondary check-btn"
                    title="Open failing check: ${check.name}"
                    @click=${() => void openExternalUrl(check.url)}
                  >✕ ${check.name}</button>`,
                )}
                ${rest > 0 ? html`<span>and ${rest} more</span>` : nothing}
              </div>`
            : nothing}
        </div>
        <div class="actions">
          <button
            class="btn ${item.reviewRequested ? 'btn-primary' : 'btn-secondary'} open-btn"
            aria-label="${item.reviewRequested ? 'Open review of' : 'Open'} ${item.title}"
            @click=${() => void openExternalUrl(item.url)}
          >
            ${item.reviewRequested ? 'Open review' : 'Open request'}
            <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M6 3.5H3.5v9h9V10"/>
              <path d="M9.5 3.5h3v3"/>
              <path d="M7.5 8.5l5-5"/>
            </svg>
          </button>
        </div>
      </li>
    `;
  }

  private renderEntry(entry: LaunchpadEntry) {
    if (entry.kind === 'single') {
      return this.renderItem(entry.item);
    }
    const lead = entry.items[0];
    return html`
      <li class="stack-group" data-stack-repo=${entry.repository}>
        <div class="stack-header">
          <span class="stack-tag">
            <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M8 2L2 5.2 8 8.4l6-3.2L8 2z"/>
              <path d="M2 8.2L8 11.4l6-3.2"/>
              <path d="M2 11.2L8 14.4l6-3.2"/>
            </svg>
            Stack
          </span>
          <span class="provider-badge" style="width:22px;height:22px;border-radius:6px" data-provider=${lead.provider} title=${LAUNCHPAD_PROVIDER_NAMES[lead.provider]}>
            ${this.renderProviderIcon(lead.provider)}
          </span>
          <span class="repository">${entry.repository}</span>
          ${entry.base ? html`<span class="stack-base-branch">on ${entry.base}</span>` : nothing}
          <span class="stack-count">${entry.items.length} PRs</span>
        </div>
        <ul class="stack-items">
          ${entry.items.map((item, index) =>
            this.renderItem(item, { index, total: entry.items.length }),
          )}
        </ul>
      </li>
    `;
  }

  private renderTornadoSpinner(size: 'sm' | 'lg') {
    const cls = size === 'lg' ? 'tornado-spinner tornado-spinner-lg' : 'tornado-spinner';
    const rimGrad = `gn-tornado-rim-${size}`;
    const bodyGrad = `gn-tornado-body-${size}`;
    const branchGrad = `gn-tornado-branch-${size}`;
    return html`<svg
      class=${cls}
      viewBox="0 0 100 100"
      fill="none"
      aria-hidden="true"
    >
      <defs>
        <linearGradient id=${rimGrad} x1="14" y1="22" x2="86" y2="30" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stop-color="#1d8cf8" />
          <stop offset="35%" stop-color="#22d3ee" />
          <stop offset="72%" stop-color="#99f6e4" />
          <stop offset="100%" stop-color="#ffffff" />
        </linearGradient>
        <linearGradient id=${bodyGrad} x1="18" y1="36" x2="80" y2="88" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stop-color="#1d6fd8" />
          <stop offset="48%" stop-color="#0ea5e9" />
          <stop offset="82%" stop-color="#38e8d8" />
          <stop offset="100%" stop-color="#b8fff4" />
        </linearGradient>
        <linearGradient id=${branchGrad} x1="20" y1="44" x2="68" y2="44" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stop-color="#22d3ee" />
          <stop offset="55%" stop-color="#7df9e5" />
          <stop offset="100%" stop-color="#ffffff" />
        </linearGradient>
      </defs>

      <!-- Tier 1: Wide upper vortex rim + inner git-branch fork -->
      <g class="tornado-tier-1">
        <!-- Back wind wisps -->
        <path
          d="M24 19C34 11 66 10 81 18"
          stroke="#38bdf8"
          stroke-width="2.4"
          stroke-linecap="round"
          opacity="0.72"
        />
        <path
          d="M27 25C36 18 66 18 75 26"
          stroke="#0ea5e9"
          stroke-width="2"
          stroke-linecap="round"
          opacity="0.55"
        />
        <!-- Main tapered crescent rim -->
        <path
          d="M20 18C13 24 15 33 28 37C46 42 74 40 83 28C88 21 81 15 71 14C78 17 81 22 76 27C68 35 45 36 30 32C20 29 18 23 24 18Z"
          fill="url(#${rimGrad})"
        />
        <!-- Flowing bright glint along the front rim -->
        <path
          class="tornado-rim-glint"
          d="M19 27C28 37 64 38 79 27"
          stroke="#ffffff"
          stroke-width="2.4"
          stroke-linecap="round"
          opacity="0.9"
        />
        <!-- Upper inner git branch fork -->
        <path
          d="M34 25H56M39 25L44 17H47M47 25L52 20H59M47 25L51 29"
          stroke="url(#${branchGrad})"
          stroke-width="2.2"
          stroke-linecap="round"
          stroke-linejoin="round"
        />
        <circle cx="33" cy="25" r="2.7" fill="#22c1f1" />
        <circle cx="47" cy="17" r="2.5" fill="#38e8d8" />
        <circle cx="59" cy="18" r="2.6" fill="#99f6e4" />
        <circle cx="52" cy="29" r="2.4" fill="#22c1f1" />
        <circle cx="59" cy="24" r="2.7" fill="#ffffff" />
      </g>

      <!-- Tier 2: Mid-funnel sweeping ribbons + signature horizontal git-branch fork -->
      <g class="tornado-tier-2">
        <path
          d="M19 39C28 48 64 50 81 36C79 44 65 53 45 53C29 53 20 47 19 39Z"
          fill="url(#${bodyGrad})"
        />
        <path
          d="M24 51C36 58 64 56 77 45C73 54 58 61 42 60C31 59 26 55 24 51Z"
          fill="url(#${bodyGrad})"
          opacity="0.92"
        />
        <!-- Horizontal git branch wrapped across mid-funnel -->
        <path
          d="M20 43C25 46 31 48 36 48C42 48 44 44 50 44H62M36 48C41 49 43 55 49 55"
          stroke="#08172e"
          stroke-width="4.4"
          stroke-linecap="round"
          stroke-linejoin="round"
        />
        <path
          d="M20 43C25 46 31 48 36 48C42 48 44 44 50 44H62M36 48C41 49 43 55 49 55"
          stroke="url(#${branchGrad})"
          stroke-width="2.3"
          stroke-linecap="round"
          stroke-linejoin="round"
        />
        <circle cx="35" cy="48" r="3" fill="#b8fff4" stroke="#08172e" stroke-width="1.3" />
        <circle cx="63" cy="43" r="3.1" fill="#ffffff" stroke="#08172e" stroke-width="1.3" />
        <circle cx="50" cy="55" r="2.9" fill="#99f6e4" stroke="#08172e" stroke-width="1.3" />
      </g>

      <!-- Tier 3: Lower funnel band + right-side git branch -->
      <g class="tornado-tier-3">
        <path
          d="M31 61C42 67 62 64 73 54C69 64 56 71 43 70C36 69 32 65 31 61Z"
          fill="url(#${bodyGrad})"
        />
        <path
          d="M57 67L63 61L74 55M63 61L59 61"
          stroke="#08172e"
          stroke-width="3.8"
          stroke-linecap="round"
          stroke-linejoin="round"
        />
        <path
          d="M57 67L63 61L74 55M63 61L59 61"
          stroke="#e6fffa"
          stroke-width="2"
          stroke-linecap="round"
          stroke-linejoin="round"
        />
        <circle cx="59" cy="61" r="2.5" fill="#ffffff" stroke="#08172e" stroke-width="1.2" />
        <circle cx="56" cy="68" r="2.4" fill="#99f6e4" stroke="#08172e" stroke-width="1.2" />
      </g>

      <!-- Tier 4: Sweeping pointed vortex tail -->
      <g class="tornado-tier-4">
        <path
          d="M65 67C59 75 49 77 46 84C44 88 47 92 50 94C44 90 42 84 45 79C48 73 58 72 65 67Z"
          fill="url(#${rimGrad})"
        />
        <path
          d="M61 73C56 79 50 81 49 87C53 84 60 81 63 75Z"
          fill="#22d3ee"
          opacity="0.85"
        />
      </g>

      <!-- Orbiting cyan/mint energy sparkles -->
      <circle class="tornado-spark" cx="27" cy="12" r="1.4" fill="#7df9e5" />
      <circle class="tornado-spark tornado-spark-2" cx="21" cy="50" r="1.8" fill="#4ee8d8" />
      <circle class="tornado-spark tornado-spark-3" cx="76" cy="48" r="1.3" fill="#e6fffa" />
      <circle class="tornado-spark tornado-spark-2" cx="67" cy="72" r="1.5" fill="#38bdf8" />
      <circle class="tornado-spark" cx="42" cy="79" r="1.4" fill="#7df9e5" />
    </svg>`;
  }

  private renderEmpty(shown: InboxItem[], scopedTotal: number, unfilteredTotal: number) {
    if (shown.length > 0) return nothing;
    const busy = this.listing || this.pending.size > 0;
    if (this.listError) {
      return html`<div class="empty" role="alert">
        Your accounts could not be read: ${this.listError}
        <button class="btn btn-secondary" @click=${() => void this.refresh()}>Retry</button>
      </div>`;
    }
    if (busy) {
      return html`<div class="empty">
        ${this.renderTornadoSpinner('lg')}
        <span>Looking for reviews and failing checks…</span>
      </div>`;
    }
    if (this.sources.length === 0) {
      return html`<div class="empty">
        Connect a GitHub, GitLab, Bitbucket or Azure DevOps account to see what is waiting for you.
        <button class="btn btn-primary connect-btn" @click=${() => this.connectAccounts()}>Connect Account</button>
      </div>`;
    }
    if (scopedTotal > 0) {
      if (this.query.trim()) {
        return html`<div class="empty">
          No items match “${this.query.trim()}”.
          <button class="btn btn-secondary" @click=${() => { this.query = ''; }}>Clear search</button>
        </div>`;
      }
      return html`<div class="empty">Nothing of this kind right now.</div>`;
    }
    if (unfilteredTotal > 0 && (this.selectedScopes.length > 0 || this.openReposOnly)) {
      return html`<div class="empty">
        No items match the current project or repository filter.
        <button class="btn btn-secondary clear-filters-btn" @click=${() => this.clearScopeFilters()}>Clear filters</button>
      </div>`;
    }
    const complete = this.sources.every((s) => {
      const outcome = this.outcomes.get(s.id);
      return outcome?.status === 'ready' && outcome.warnings.length === 0;
    });
    return html`<div class="empty">
      ${complete
        ? 'All clear: no reviews are waiting for you and none of your requests has a failing check.'
        : 'Nothing was found, but not everything could be checked.'}
    </div>`;
  }

  render() {
    if (!this.open) return nothing;
    const allItems = mergeInbox(
      this.sources.map((source) => {
        const outcome = this.outcomes.get(source.id);
        return { source, items: outcome?.status === 'ready' ? outcome.items : [] };
      }),
    );
    const repoScopedItems = this.openReposOnly
      ? allItems.filter((item) => matchesOpenRepository(item, this.openRepositories))
      : allItems;
    const availableScopes = Array.from(
      new Set([...repoScopedItems.map((item) => launchpadScopeOf(item)), ...this.selectedScopes]),
    ).sort((a, b) => a.localeCompare(b));
    const items = repoScopedItems.filter((item) => {
      if (this.selectedScopes.length > 0 && !this.selectedScopes.includes(launchpadScopeOf(item))) {
        return false;
      }
      return true;
    });
    const q = this.query.trim().toLowerCase();
    const shown = items.filter(FILTERS[this.filter].keep).filter((item) => {
      if (!q) return true;
      return (
        item.title.toLowerCase().includes(q) ||
        item.repository.toLowerCase().includes(q) ||
        item.author.toLowerCase().includes(q) ||
        String(item.number).includes(q)
      );
    });
    const loading = this.sources.filter((s) => this.pending.has(s.id));
    const busy = this.listing || this.pending.size > 0;
    const showScopeBar = availableScopes.length > 1 || this.selectedScopes.length > 0;
    return html`
      <div class="content">
        <div class="controls-bar">
          <div class="stat-grid" role="group" aria-label="Show">
            ${(Object.keys(FILTERS) as Filter[]).map((id) => {
              const count = items.filter(FILTERS[id].keep).length;
              return html`<button
                class="filter stat-card"
                data-filter=${id}
                aria-pressed=${this.filter === id ? 'true' : 'false'}
                @click=${() => { this.filter = id; }}
              >
                <span class="stat-label">${FILTERS[id].label}</span>
                <span class="stat-value filter-count ${count === 0 ? 'zero' : ''}">${count}</span>
              </button>`;
            })}
          </div>
          <div class="toolbar">
            <div class="search-box">
              <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" aria-hidden="true">
                <circle cx="7" cy="7" r="4.5"/>
                <path d="M10.5 10.5L14 14"/>
              </svg>
              <input
                class="search-input"
                type="text"
                aria-label="Filter pull requests"
                placeholder="Search title, repo, #number, or author…"
                .value=${this.query}
                @input=${(e: Event) => { this.query = (e.target as HTMLInputElement).value; }}
              />
              ${this.query
                ? html`<button
                    class="search-clear"
                    type="button"
                    aria-label="Clear search"
                    @click=${() => { this.query = ''; }}
                  >×</button>`
                : nothing}
            </div>
            <div class="toggle-group">
              <button
                class="filter toggle-chip"
                data-toggle="open-repos"
                aria-pressed=${this.openReposOnly ? 'true' : 'false'}
                title="Only show items for currently open repository tabs"
                @click=${() => settingsStore.getState().setLaunchpadOpenReposOnly(!this.openReposOnly)}
              >
                <span class="toggle-dot" aria-hidden="true"></span>
                Open repos only
              </button>
              <button
                class="filter toggle-chip"
                data-toggle="direct-reviews"
                aria-pressed=${this.directReviewsOnly ? 'true' : 'false'}
                title="Exclude Azure DevOps pull requests assigned only to a team or group"
                @click=${() => settingsStore.getState().setLaunchpadDirectReviewsOnly(!this.directReviewsOnly)}
              >
                <span class="toggle-dot" aria-hidden="true"></span>
                Direct reviews only
              </button>
            </div>
            <div class="header-actions">
              ${this.refreshedAt && !this.pending.size
                ? html`<span data-refresh-time>Last refresh ${this.refreshedAt.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })}</span>`
                : nothing}
              <button
                class="btn btn-secondary refresh-btn ${busy ? 'spinning' : ''}"
                ?disabled=${busy}
                @click=${() => void this.refresh()}
              >
                <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                  <path d="M13.5 8a5.5 5.5 0 1 1-1.4-3.67"/>
                  <path d="M13.5 2.5v2.75h-2.75"/>
                </svg>
                Refresh
              </button>
            </div>
          </div>
          ${showScopeBar
            ? html`<div class="scope-bar" role="group" aria-label="Filter by project or owner">
                <span class="scope-label">Projects</span>
                ${availableScopes.map(
                  (scope) => html`<button
                    class="scope-pill"
                    data-scope=${scope}
                    aria-pressed=${this.selectedScopes.includes(scope) ? 'true' : 'false'}
                    @click=${() => this.toggleScope(scope)}
                  >${scope}</button>`,
                )}
                ${this.selectedScopes.length > 0
                  ? html`<button
                      class="scope-clear"
                      type="button"
                      @click=${() => this.clearSelectedScopes()}
                    >Clear</button>`
                  : nothing}
              </div>`
            : nothing}
        </div>
        ${loading.length > 0
          ? html`<div class="loading-banner loading" role="status">
              ${this.renderTornadoSpinner('sm')}
              <span>Checking ${loading.map((s) => this.sourceName(s)).join(', ')}…</span>
            </div>`
          : nothing}
        <div class="notices">
          ${this.listError && shown.length > 0
            ? html`<div class="notice" role="alert">
                <span>Your accounts could not be read. ${this.listError}. Showing results from the previous refresh.</span>
                <button class="btn btn-secondary retry-btn" @click=${() => void this.refresh()}>Retry</button>
              </div>`
            : nothing}
          ${this.sources.map((source) => this.renderNotice(source))}
        </div>
        ${shown.length > 0
          ? html`<ul class="list">${groupInboxStacks(shown).map((entry) => this.renderEntry(entry))}</ul>`
          : this.renderEmpty(shown, items.length, allItems.length)}
      </div>
    `;
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'gn-launchpad-dialog': GnLaunchpadDialog;
  }
}
