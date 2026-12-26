import { expect } from '@open-wc/testing';
import { pushOverlay, resetOverlayStack } from '../../utils/overlay-stack.ts';
import { keyboardService, registerDefaultShortcuts } from '../keyboard.service.ts';
import { acceleratorForMenuItem } from '../app-menu.service.ts';

function press(target: EventTarget, key: string, modifiers: KeyboardEventInit = {}): KeyboardEvent {
  const event = new KeyboardEvent('keydown', {
    key,
    bubbles: true,
    composed: true,
    cancelable: true,
    ...modifiers,
  });
  target.dispatchEvent(event);
  return event;
}

describe('history shortcuts', () => {
  const commands: string[] = [];
  const noop = () => undefined;

  beforeEach(() => {
    commands.length = 0;
    registerDefaultShortcuts({
      navigateUp: noop,
      navigateDown: noop,
      selectCommit: noop,
      stageAll: noop,
      unstageAll: noop,
      commit: noop,
      refresh: noop,
      search: noop,
      openSettings: noop,
      toggleLeftPanel: noop,
      toggleRightPanel: noop,
      selectTab: (index) => commands.push(`tab ${index}`),
      openCommandPalette: () => commands.push('palette'),
      historyCommand: (command) => commands.push(command),
    });
  });

  afterEach(() => {
    resetOverlayStack();
    keyboardService.resetAllBindings();
  });

  it('switches, cycles, resets and navigates without taking over modified shortcuts', () => {
    for (const key of ['1', '2', '3', '4', 'n', 'p', '0', ',', '.']) {
      expect(press(document, key).defaultPrevented, key).to.be.true;
    }
    press(document, '2', { ctrlKey: true });
    press(document, '4', { metaKey: true });
    press(document, 'p', { metaKey: true });
    expect(commands).to.deep.equal([
      'classic',
      'river',
      'atlas',
      'metro',
      'next',
      'previous',
      'reset',
      'back',
      'forward',
      'tab 1',
      'tab 3',
      'palette',
    ]);
  });

  it('respects editors, terminals, menus and overlays even after a Ctrl/Cmd rebind', () => {
    expect(keyboardService.rebind('history-next', { key: '2', ctrl: true })).to.be.false;
    expect(keyboardService.rebind('history-next', { key: 'm', ctrl: true })).to.be.true;
    expect(acceleratorForMenuItem('history-next')).to.be.null;

    const host = document.createElement('div');
    const root = host.attachShadow({ mode: 'open' });
    root.innerHTML = `
      <input><textarea></textarea><select></select><div contenteditable></div>
      <div role="menu"><button></button></div><div role="dialog"><button></button></div>
      <div class="export-menu"><button></button></div>
      <gn-terminal-panel></gn-terminal-panel>`;
    document.body.append(host);
    try {
      for (const target of root.querySelectorAll('*')) {
        expect(press(target, '2').defaultPrevented, target.outerHTML).to.be.false;
        expect(press(target, 'm', { metaKey: true }).defaultPrevented, target.outerHTML).to.be
          .false;
      }
      pushOverlay(host);
      expect(press(document, 'm', { ctrlKey: true }).defaultPrevented).to.be.false;
      expect(commands).to.be.empty;
      resetOverlayStack();
      press(document, 'n');
      press(document, 'm', { ctrlKey: true });
      expect(commands).to.deep.equal(['next']);
    } finally {
      host.remove();
    }
  });

  it('accepts digits produced with Shift on AZERTY layouts', () => {
    for (const key of ['1', '2', '3', '4', '0']) press(document, key, { shiftKey: true });
    expect(commands).to.deep.equal(['classic', 'river', 'atlas', 'metro', 'reset']);
  });

  it('leaves composition and keys already handled by a local control alone', () => {
    expect(press(document, '3', { isComposing: true }).defaultPrevented).to.be.false;
    document.body.addEventListener('keydown', (event) => event.preventDefault(), { once: true });
    press(document.body, '4');
    expect(commands).to.be.empty;
  });
});
