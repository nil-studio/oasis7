import { createUniqueId, For } from "solid-js";

// Decorative cover only. Player positions, claims and the live map belong to the world view.
export function MiningBelt() {
  const id = createUniqueId();
  const paint = name => "url(#" + id + name + ")";
  return <svg viewBox="0 0 720 360" aria-hidden="true" focusable="false">
    <defs>
      <linearGradient id={id+"sky"} x2="0" y2="1">
        <stop stop-color="#071322"/><stop offset=".44" stop-color="#15324a"/>
        <stop offset=".74" stop-color="#497f82"/><stop offset="1" stop-color="#efbe83"/>
      </linearGradient>
      <linearGradient id={id+"planet"} x1=".32" y1="0" x2=".47" y2=".48">
        <stop stop-color="#a6e8db"/><stop offset=".1" stop-color="#5daaaa"/>
        <stop offset=".52" stop-color="#2c5e71"/><stop offset="1" stop-color="#17354d"/>
      </linearGradient>
      <radialGradient id={id+"glow"}>
        <stop stop-color="#dafded"/><stop offset=".34" stop-color="#70ebd3" stop-opacity=".52"/>
        <stop offset="1" stop-color="#28b09e" stop-opacity="0"/>
      </radialGradient>
      <linearGradient id={id+"shade"} x2="0" y2="1">
        <stop stop-color="#0d181b" stop-opacity="0"/><stop offset="1" stop-color="#0d181b"/>
      </linearGradient>
    </defs>
    <path fill={paint("sky")} d="M0 0h720v360H0z"/>
    <For each={Array.from({ length: 127 }, (_, i) => i)}>{i =>
      <circle cx={(i*83+19)%720} cy={(i*53+i*i*7)%209} r={i%11 ? .7 : 1.4}
        fill="#beefed" opacity={.22 + (i%7)/10} />
    }</For>
    <path fill="#e8ffed" d="m364 46 1 5 5 1-5 1-1 5-1-5-5-1 5-1Zm280 23 1 4 4 1-4 1-1 4-1-4-4-1 4-1Z"/>
    <path stroke="#b4e8ee" stroke-width="2" opacity=".55" d="m203 159 109-46m-65 45 44-19m267-75 56-26"/>
    <g transform="rotate(-14 120 340)">
      <circle cx="120" cy="340" r="200" fill={paint("planet")} stroke="#d4f3df" stroke-width="2"/>
      <path fill="none" stroke="#92d3cb" opacity=".26" stroke-width="10" d="M10 180q100 21 217-5M-20 207q127 24 238 0m-94-9 75-8"/>
      <ellipse cx="119" cy="272" rx="331" ry="26" fill="none" stroke="#94c8bc" stroke-width="8" opacity=".4"/>
      <ellipse cx="119" cy="272" rx="356" ry="33" fill="none" stroke="#c5e1cd" opacity=".8"/>
    </g>
    <For each={[[37,132,.58], [286,171,.68], [321,155,.25], [350,139,.42], [410,99,.65],
      [473,48,.21], [514,19,.39], [571,30,.78], [685,110,1.4], [665,144,.37], [641,173,.27]]}>
      {([x,y,r]) => <g transform={"translate("+x+" "+y+") scale("+r+")"}>
        <path fill="#122536" d="m-20-6 11-12 17 2 14 13-3 14-16 6-20-5Z"/>
        <path fill="#486678" d="m-20-6 11-12 17 2-9 13-16 15Z"/>
        <path fill="#82a5a2" d="m-20-6 11-12 17 2-16 3Z"/>
        <path fill="#294257" d="m8-16 14 13-14-1-10 11Z"/>
      </g>}
    </For>
    <path fill="#315263" d="M0 225 73 199l41 20 18-6 38 25 39-14 55 16 28-16 52 12 42-17 30 8 68-27 66 12 63-33 27 7 49-28 31 5v151H0Z"/>
    <path fill="#182d3d" d="M0 149 61 191l28 9 32 43 39-7 31 25 43-2 24 16 46-9 20-20 27 28 76-22 57 1 54-20 58 9 36-34 32-7 29-36 27-16v211H0Z"/>
    <path fill="#456275" d="M0 149 61 191l28 9 32 43-72-36Zm720 0-27 16-29 36 27-15Zm-84 58 28-6-17 19-58 38Z"/>
    <path fill="#33444a" d="m0 310 89-44 101 23 87-12 37-15 111 11 140-17 96 7 59 20v77H0Z"/>
    <path fill="#53636a" d="m190 289 87-12 37-15 77 10-102 13-68 21Zm181-9 145-20-39 20-44 7Z"/>
    <path fill="#142732" d="m0 227 51-4 99 76 36-5 49 24 93-12 103 21 52-11 111-1 32-28 42-26 52-21v120H0Z"/>
    <path fill="#254956" d="m0 227 51-4 99 76-76-32Zm151 72 35-5 49 24-52-14Zm485-15 32-23 52-21-37 33Z"/>
    <For each={[[74,257,1.2], [103,264,.85], [120,276,.45], [244,300,.55],
      [290,282,.72], [313,282,1], [332,290,.48], [642,293,.82], [668,280,1.7], [694,269,1.1]]}>
      {([x,y,r]) => <g transform={"translate("+x+" "+y+") scale("+r+")"}>
        <path fill="#267583" d="m-10-8 9-38 9-8 5 12-3 38-11 5Z"/>
        <path fill="#79d5c2" d="m-10-8 9-38 6 6-6 41Z"/>
        <path fill="#c7ffee" d="m-1-46 9-8 5 12-8 2Z"/>
        <path fill="#4aa9a8" d="m5-40 8-2-3 38-11 5Z"/>
      </g>}
    </For>
    <ellipse cx="502" cy="294" rx="123" ry="16" fill="#061418"/>
    <g stroke="#0e1b25" stroke-width="5" stroke-linejoin="round">
      {/* Treads and suspension */}
      <path fill="#233340" d="M454 241h135l20 17-4 25-16 10H449l-16-19 4-20Z"/>
      <path fill="#091821" d="M417 242h107l18 17-3 24-16 14H416l-17-17v-20Z"/>
      <path stroke="#56606b" stroke-dasharray="8 4" d="M417 244h106l17 16-3 21-15 14H417l-16-16v-18Z" fill="none"/>
      <For each={[429,468,507,576]}>{x => <g>
        <circle fill="#71818a" cx={x} cy="268" r="17"/>
        <circle fill="#253847" cx={x} cy="268" r="9"/>
        <circle fill="#ffb745" stroke="none" cx={x} cy="268" r="4"/>
      </g>}</For>
      {/* Power unit and chassis */}
      <path fill="#a44d21" d="M521 161h50l19 18v54l-27 13h-35Z"/>
      <path fill="#e8892b" d="m521 161 17-11h27l25 20-19 9Z"/>
      <path fill="#626c74" d="M548 180h34v39h-34z"/>
      <path d="M553 190h23m-23 9h23m-23 9h23"/>
      <path fill="#ffbd4d" d="M435 172h84l24 22v44l-21 8h-89l-15-23v-36Z"/>
      <path fill="#a15828" d="m519 172 24 22v44l-21 8-13-21 1-37Z"/>
      <path fill="#354552" d="M447 209h50v31h-50z"/>
      <path stroke="#d7e8d9" stroke-width="3" d="M457 216v15m10-15v15m10-15v15m10-15v15"/>
      <path fill="#3c505e" d="M463 148h42v27h-42z"/>
      <path d="M536 103 558 68" stroke="#567079"/>
      <circle cx="559" cy="65" r="7" fill="#ffc854"/>
      {/* Survey head */}
      <path fill="#aa602b" d="M451 95h83l22 16v42l-34 15-82-23Z"/>
      <path fill="#ffe2a4" d="m428 104 23-17h78l27 24-45 3Z"/>
      <path fill="#ffc264" d="M435 100h72l18 13v40l-14 15h-75l-18-13v-40Z"/>
      <path fill="#102839" d="M437 113h63l10 8v23l-10 10h-63l-8-10v-22Z"/>
      <path stroke="#afffee" stroke-linecap="round" stroke-width="9" d="M449 128v10m33-10v10"/>
      <path stroke="#d87d27" stroke-width="5" d="M535 122v20m9-20v17"/>
      {/* Prospecting tool */}
      <path fill="#d7832d" d="m445 189-16 26-49-28-36 46-17-19 45-60Z"/>
      <path stroke="#ffe098" stroke-width="6" fill="none" d="m430 188-56-26-36 47"/>
      <circle cx="440" cy="201" r="22" fill="#6a8490"/><circle cx="440" cy="201" r="10" fill="#ffb840"/>
      <circle cx="377" cy="173" r="16" fill="#364f5c"/><circle cx="377" cy="173" r="6" fill="#a5d2ca"/>
      <path fill="#8ba9aa" d="m332 204 23 21-18 16-24-17Z"/>
      <path fill="#e6dbb3" d="m318 228 15 10-25 19Z"/>
    </g>
    <circle fill={paint("glow")} cx="308" cy="257" r="48"/>
    <path stroke="#ddfff2" stroke-width="2" d="m295 255-17-7m10 21 12-8m7-21-5-12m18 30 18 3m-14 6 6 6"/>
    <path fill="#0b1b23" d="m0 286 32-13 83 35 18-3 59 27 70-10 75 18 133-8 134-18 66-26 50-9v81H0Z"/>
    <path fill={paint("shade")} d="M0 284h720v76H0z"/>
  </svg>;
}
