export const styles = `
  :host { all: initial; font: 14px/1.5 system-ui, sans-serif; color: #203737; color-scheme: light }
  * { box-sizing: border-box }
  [hidden], p:empty { display: none !important }
  button, input, textarea, select { font: inherit; color: inherit; padding: 8px 12px; background: white; border: 1px solid #cedbd9; border-radius: 9px }
  button, select { cursor: pointer }
  button:hover { background: #ecf6f4 }
  :focus-visible { outline: 3px solid #64cabc; outline-offset: 1px }
  button:disabled { opacity: .55; cursor: wait }
  .pin { position: fixed; z-index: 2147483600; width: 32px; height: 32px; padding: 0; border-radius: 50% 50% 50% 4px;
    border: 2px solid white; font-weight: 700; font-size: 19px; color: #006a62; background: #d7f4ec;
    box-shadow: 0 2px 9px #133b3440; opacity: 0; pointer-events: none }
  .pin.hover, .pin:hover, .pin:focus-visible, .pin.existing { opacity: 1; pointer-events: auto }
  .pin.existing, .submit { background: #006a62; color: white; font-size: 14px }
  .pin.resolved { background: #52686b }
  .pin:hover, .submit:hover { background: #004d47; color: white }
  .pin:hover, .pin:focus-visible { z-index: 2147483601 }
  .preview { display: none; position: absolute; right: 0; top: 36px; background: #163437; color: white; padding: 12px;
    text-align: left; font: 14px/1.6 system-ui; white-space: pre-line; overflow-wrap: anywhere; width: max-content;
    max-width: min(260px, 65vw); max-height: 30vh; overflow: hidden; border-radius: 10px; box-shadow: 0 5px 20px #133b3433 }
  .above .preview { top: auto; bottom: 36px }
  .left .preview { left: 0; right: auto }
  .pin:hover .preview, .pin:focus-visible .preview { display: block }
  @media (any-pointer: coarse) { .pin { opacity: 1; pointer-events: auto } }
  aside { display: flex; flex-direction: column; position: fixed; z-index: 2147483610; inset: 12px 12px 12px auto;
    width: min(380px, 100vw - 24px); background: white; border: 1px solid #d6e4e1; border-radius: 17px;
    box-shadow: 0 16px 64px #15323633; overflow-wrap: anywhere; overflow: auto }
  header, footer, .filters { display: flex; align-items: center; justify-content: space-between; gap: 12px }
  header, .filters, form { padding: 15px 18px }
  header { border-bottom: 1px solid #e3eceb }
  .close { font-size: 24px; line-height: 1; border: 0 }
  h2 { margin: 0; font-size: 18px }
  .content { flex: 1; min-height: 90px; overflow: auto; padding: 16px 18px }
  .card { display: grid; gap: 5px; width: 100%; text-align: left; margin-bottom: 10px; padding: 14px }
  .card span, blockquote { display: -webkit-box; -webkit-line-clamp: 3; -webkit-box-orient: vertical; overflow: hidden }
  blockquote { padding: 5px 12px; margin: 10px 0; color: #466063; border-left: 3px solid #71bcae; background: #f3f9f8 }
  article { padding: 15px 0; border-bottom: 1px solid #edf2f1 }
  article small { display: block }
  article p { white-space: pre-wrap; margin: 7px 0 0 }
  small { color: #556d70; font-size: 12px }
  form { display: grid; gap: 10px; border-top: 1px solid #e3eceb }
  input, textarea { min-width: 0; width: 100%; resize: vertical }
  .submit { margin-left: auto }
  p[role] { margin: 8px 18px; color: #596d71 }
  p[role=alert] { color: #992f23 }
  @media (max-width: 650px) {
    aside { inset: auto 0 0; width: 100%; height: 68dvh; border-radius: 17px 17px 0 0 }
    header, .filters, form { padding: 10px 14px }
    input, textarea { font-size: 16px }
  }
`
