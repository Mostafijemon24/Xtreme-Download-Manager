/*
 * XDM Manager Integration - 16px line icons, built with DOM APIs (no innerHTML).
 * Shared by popup.html and options.html.
 */
(() => {
  'use strict';

  const SVG_NS = 'http://www.w3.org/2000/svg';

  // Each icon: list of [tagName, attributes]. Drawn on a 16x16 grid, 1.5px strokes.
  const ICONS = {
    logo: [
      ['rect', { x: '0.5', y: '0.5', width: '15', height: '15', rx: '3.5', fill: '#2563eb', stroke: 'none' }],
      ['path', { d: 'M8 3.5v6.5', stroke: '#fff' }],
      ['path', { d: 'M5 7.5 8 10.5 11 7.5', stroke: '#fff' }],
      ['path', { d: 'M4.5 12.5h7', stroke: '#fff' }]
    ],
    download: [
      ['path', { d: 'M8 2.5v8' }],
      ['path', { d: 'M4.5 7 8 10.5 11.5 7' }],
      ['path', { d: 'M3 13.5h10' }]
    ],
    video: [
      ['rect', { x: '1.75', y: '4', width: '9', height: '8', rx: '1.5' }],
      ['path', { d: 'M10.75 7 14.25 5v6l-3.5-2' }]
    ],
    audio: [
      ['path', { d: 'M6 11.5V3.5l7-1.5v8' }],
      ['circle', { cx: '4.25', cy: '11.75', r: '1.75' }],
      ['circle', { cx: '11.25', cy: '10.25', r: '1.75' }]
    ],
    send: [
      ['path', { d: 'M9 2.5h4.5V7' }],
      ['path', { d: 'M13.5 2.5 7 9' }],
      ['path', { d: 'M11.5 9.5v3a1 1 0 0 1-1 1h-7a1 1 0 0 1-1-1v-7a1 1 0 0 1 1-1h3' }]
    ],
    settings: [
      ['path', { d: 'M2 4.5h12' }],
      ['path', { d: 'M2 11.5h12' }],
      ['circle', { cx: '5.5', cy: '4.5', r: '1.75', style: 'fill: var(--bg, #fff)' }],
      ['circle', { cx: '10.5', cy: '11.5', r: '1.75', style: 'fill: var(--bg, #fff)' }]
    ],
    lock: [
      ['rect', { x: '3', y: '7', width: '10', height: '7', rx: '1.5' }],
      ['path', { d: 'M5.25 7V5a2.75 2.75 0 0 1 5.5 0v2' }]
    ],
    refresh: [
      ['path', { d: 'M13.25 8A5.25 5.25 0 1 1 11.7 4.3' }],
      ['path', { d: 'M13 2v3h-3' }]
    ]
  };

  function icon(name) {
    const svg = document.createElementNS(SVG_NS, 'svg');
    svg.setAttribute('viewBox', '0 0 16 16');
    svg.setAttribute('width', '16');
    svg.setAttribute('height', '16');
    svg.setAttribute('fill', 'none');
    svg.setAttribute('stroke', 'currentColor');
    svg.setAttribute('stroke-width', '1.5');
    svg.setAttribute('stroke-linecap', 'round');
    svg.setAttribute('stroke-linejoin', 'round');
    svg.setAttribute('aria-hidden', 'true');
    svg.setAttribute('focusable', 'false');
    svg.classList.add('icon');
    for (const [tag, attrs] of ICONS[name] || []) {
      const el = document.createElementNS(SVG_NS, tag);
      for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, v);
      svg.appendChild(el);
    }
    return svg;
  }

  /** Replaces the content of every [data-icon] element with its icon. */
  function hydrate(root = document) {
    for (const el of root.querySelectorAll('[data-icon]')) {
      el.replaceChildren(icon(el.getAttribute('data-icon')));
    }
  }

  globalThis.DPIcons = { icon, hydrate };
})();
