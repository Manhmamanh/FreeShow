export default class Lower extends HTMLElement {
  async load({ data }) {
    this.innerHTML = `<style>
      .box{position:absolute;left:120px;bottom:140px;transform:translateX(-140%);transition:transform .5s ease;font-family:sans-serif}
      .box.on{transform:none}
      .n{background:#F37021;color:#fff;font:700 54px sans-serif;padding:14px 32px}
      .r{background:#003A70;color:#fff;font:400 34px sans-serif;padding:10px 32px}
      .x{background:#fff;color:#003A70;font:600 30px sans-serif;padding:8px 32px;display:none}
      .box.s1 .x{display:block}
      .flash{outline:8px solid #fff}
    </style><div class="box"><div class="n"></div><div class="r"></div><div class="x"></div></div>`;
    this.box = this.querySelector('.box');
    this.data = data; this.render(); this.step = undefined;
  }
  render(){ this.querySelector('.n').textContent=this.data.name||''; this.querySelector('.r').textContent=this.data.role||''; this.querySelector('.x').textContent=this.data.extra||''; }
  async dispose(){ this.innerHTML=''; }
  async updateAction({ data }) { Object.assign(this.data, data); this.render(); }
  async playAction({ goto, delta }) {
    let t = goto !== undefined ? goto : (this.step === undefined ? -1 : this.step) + (delta ?? 1);
    if (t >= 2) { await this.stopAction({}); return { statusCode: 200, currentStep: undefined }; }
    this.step = t; this.box.classList.add('on'); this.box.classList.toggle('s1', t === 1);
    return { statusCode: 200, currentStep: t };
  }
  async stopAction() { this.box.classList.remove('on','s1'); this.step = undefined; }
  async customAction({ id }) { if (id === 'flash') { this.box.classList.toggle('flash'); } }
}
