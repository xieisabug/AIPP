(() => {
    const React = (window as any).React as typeof import("react");
    const theme = "crayon-christmas";
    const preference = "aipp.crayon-christmas.snow";
    const red = "#a23720", green = "#315935", gold = "#d29920";

    // Draw once in the same 241 × 370 coordinates used by the snow ledges.
    function drawTree() {
        const art = document.createElement("canvas");
        art.width = 482;
        art.height = 740;
        const c = art.getContext("2d")!;
        c.scale(2, 2);
        c.lineCap = c.lineJoin = "round";
        let seed = 34711;
        const random = () => (seed = seed * 16807 % 2147483647) / 2147483647;
        const jitter = () => random() - .5;
        function chalk(path: string, color: string, width: number, scatter = 1) {
            c.strokeStyle = color;
            for (let i = 0; i < 12; i++) {
                c.save();
                c.translate(jitter() * width * .4 * scatter, jitter() * width * .42 * scatter);
                c.globalAlpha = i === 0 ? .62 : .28;
                c.lineWidth = width * (i === 0 ? .69 : random() * .65 + .22);
                c.stroke(new Path2D(path.replace(/[0-9]+/g, s => String(+s + jitter() * scatter * 2.6))));
                c.restore();
            }
        }
        function star(x: number, y: number, size: number, angle: number) {
            c.save();
            c.translate(x, y);
            c.rotate(angle);
            c.scale(size / 24, size / 24);
            chalk("M12 1L18 25L1 10L26 8L5 24Z", gold, 3);
            c.restore();
        }
        chalk("M115 323L109 356L130 354L125 326L119 353L121 333", "#822917", 7);
        chalk("M112 47C110 73 94 75 100 89Q104 94 116 83", red, 5);
        chalk("M131 79C168 106 60 116 74 135C89 155 174 98 151 96M134 84C152 104 77 114 83 134Q94 144 140 112", red, 5, 1.4);
        chalk("M88 125Q55 154 114 137C174 116 181 120 163 147C133 184 46 174 47 201C48 226 155 182 179 157", red, 5.5, 1.6);
        chalk("M169 130C163 165 42 181 57 201C72 221 194 170 172 154M58 183C7 232 117 211 161 175", red, 3, 1.6);
        chalk("M75 210C29 224 15 252 53 256C83 259 227 204 186 184M53 222C6 275 178 217 181 189", red, 5, 1.4);
        chalk("M170 189C220 170 231 203 190 231C131 271 13 266 19 301C24 330 218 275 220 248Q222 218 179 247", red, 5.5, 1.6);
        chalk("M198 195C221 222 128 253 78 266Q12 283 29 301C68 321 210 267 211 248M47 268C12 277 4 313 43 314", red, 3.2, 2);
        chalk("M43 313C13 334 55 344 134 320C204 299 240 267 215 263M66 315C2 351 207 310 221 273M48 332Q95 354 198 305", red, 5.3, 1.7);
        chalk("M145 96Q156 119 68 144Q92 172 179 174Q163 221 29 255Q111 299 224 274", green, 10, 1.35);
        chalk("M143 91C146 110 108 127 69 136M67 146Q102 185 182 180Q144 237 33 262Q116 303 218 283", gold, 4.6);
        chalk("M70 140Q111 172 181 170M173 187Q141 228 27 251Q135 292 219 269", green, 2.8);
        star(87,91,19,-.27);
        star(134,139,21,.13);
        star(91,203,23,.15);
        star(165,242,22,-.22);
        star(60,295,24,-.1);
        [[127,70,7],[60,166,7],[114,192,8],[198,169,6],[37,216,6],[121,247,8],[155,303,8],[216,231,7],[82,345,5]]
            .forEach(([x,y,s],i) => chalk("M" + x + " " + y + "l1 1", i === 1 || i === 4 ? green : gold, s, .6));
        chalk("M110 42Q83 11 66 24Q52 51 67 55Q86 58 111 42M119 39C153 8 173 4 170 43Q167 56 122 43M110 47L76 82L91 76L94 85L115 49M124 44L154 73L141 70L141 82L117 49", red, 4.1);
        chalk("M112 37C48 2 64 29 66 55Q80 67 112 42M122 39C158 10 180 29 169 47Q148 62 122 41M110 45L90 71M122 48L139 67", green, 3);
        chalk("M107 35Q113 28 122 34L121 46L108 47L108 37L114 40L119 35", red, 6);
        const pixels = c.getImageData(0, 0, art.width, art.height);
        const d = pixels.data;
        for (let i = 0; i < d.length; i += 4) {
            if (!d[i + 3]) continue;
            const grain = random(), shade = jitter() * 39;
            d[i] += shade;
            d[i + 1] += shade;
            d[i + 2] += shade;
            d[i + 3] *= grain < .1 ? grain * 2 : grain < .22 ? .64 : 1;
        }
        c.putImageData(pixels, 0, 0);
        return art;
    }

    // Each strip carries a local snow height profile. Only a full strip slides.
    function ledge(x0:number, y0:number, cx:number, cy:number, x1:number, y1:number,
                   start:number, end:number, depth:number, limit:number) {
        const points = Array.from({ length: 33 }, (_, i) => {
            const u = i / 32, t = start + (end - start) * u, v = 1 - t;
            const x = v*v*x0 + 2*v*t*cx + t*t*x1;
            const y = v*v*y0 + 2*v*t*cy + t*t*y1;
            const shape = Math.sin(Math.PI*u)**.55 * (.91 + .09*Math.sin(14*u+x0) + .05*Math.sin(23*u));
            return { x, y, shape, depth: depth * shape };
        });
        if (points[0].x > points[32].x) points.reverse();
        return { points, limit, slip: 0, direction: points[0].y > points[32].y ? -1 : 1 };
    }
    type Strip = ReturnType<typeof ledge>;
    type Particle = { x:number; y:number; radius:number; vx:number; vy:number; age:number; life:number };
    const random = Math.random;
    const clamp = (value:number, max:number) => Math.max(0, Math.min(max, value));

    function scene(canvas: HTMLCanvasElement, main: HTMLElement, capsule: HTMLElement, input: HTMLElement) {
        const ctx = canvas.getContext("2d")!;
        const art = drawTree();
        const strips = [
            ledge(64,24,72,10,109,35,.01,.92,2.6,8),
            ledge(124,33,161,-1,169,24,.02,.97,2,9),
            ledge(145,94,156,117,68,142,.24,.98,5,12),
            ledge(68,142,92,170,179,172,.1,.93,6,12),
            ledge(179,172,163,219,29,253,.12,.61,3,11),
            ledge(179,172,163,219,29,253,.59,.99,6,12),
            ledge(29,253,111,297,224,272,.02,.45,4,13),
            ledge(29,253,111,297,224,272,.445,.96,8,11)
        ];
        const ready: Strip[] = [];
        const particles: Particle[] = [];
        const height = new Float32Array(161);
        for (let i = 0; i < height.length; i++) height[i] = 3 + Math.sin(i*.16) + random();
        let width = 0, top = 0, left = 0, right = 0, scale = 0, treeX = 0, treeY = 0;
        let time = 0, nextSlide = 2, sentAt = -2, frame = 0, last = 0;
        let active = false, visible = false, snow = true;
        let flakes: ReturnType<typeof spawn>[] = [];

        function spawn(initial: boolean) {
            const z = random()**1.5;
            const x = scale > .38 && random() < .28 ? treeX + (22 + random()*200)*scale : random()*width;
            return { x, y: initial ? random()*top : 0, z, radius: .55+z*2.15,
                speed: 29+z*58+random()*18, phase: random()*6.28 };
        }

        function catchFlake(f: ReturnType<typeof spawn>, oldY: number) {
            if (!scale || f.z > .94) return false;
            const x = (f.x-treeX)/scale;
            if (x < 20 || x > 226) return false;
            for (const strip of strips) {
                const p = strip.points;
                if (strip.slip || x < p[0].x || x > p[32].x) continue;
                // Different depths in the snowfall let flakes reach lower ribbons.
                if ((f.z > .71 && p[16].y < 240) || (f.z > .54 && p[16].y < 152)) continue;
                let k = 1;
                while (k < 32 && p[k].x < x) k++;
                const a = p[k-1], b = p[k], u = (x-a.x)/(b.x-a.x);
                const surface = treeY + scale*((a.y-a.depth)*(1-u)+(b.y-b.depth)*u) - f.radius*.6;
                if (oldY > surface || f.y < surface) continue;
                const gain = (.84+.68*f.radius)*(scale < .4 ? 2 : 1)*(p[16].y < 40 ? .5 : 1);
                let sum = 0, capacity = 0;
                p.forEach((point, i) => {
                    const added = gain*point.shape*(.24+.76*Math.exp(-(i-k)*(i-k)/68));
                    point.depth = Math.min(point.depth+added, strip.limit*1.12*point.shape);
                    sum += point.depth;
                    capacity += point.shape*strip.limit;
                });
                if (sum >= capacity && !ready.includes(strip)) ready.push(strip);
                return true;
            }
            return false;
        }

        function detach(strip: Strip) {
            strip.points.forEach((p, i) => {
                const size = Math.min(5, p.depth*.52)*scale;
                if (size > .4 && i%2 === 0) {
                    for (let j = 0; j < 3; j++) {
                        particles.push({
                            x: treeX+scale*(p.x+strip.direction*7), y: treeY+scale*(p.y-p.depth*.36+4),
                            vx: strip.direction*28+(i-16)*.5+(random()-.5)*(j ? 90 : 11),
                            vy: j ? random()*65-53 : random()*22, radius: j ? size*(.12+random()*.35) : size,
                            age: 0, life: 0
                        });
                    }
                }
                p.depth *= .1;
            });
            strip.slip = 0;
        }

        function drawTreeSnow(dt: number) {
            if (time >= nextSlide && ready.length) {
                ready.shift()!.slip = .001;
                nextSlide = time + 1.2 + random()*.8;
            }
            ctx.save();
            ctx.translate(treeX, treeY);
            ctx.scale(scale, scale);
            for (const strip of strips) {
                if (strip.slip) {
                    strip.slip += dt/.32;
                    if (strip.slip >= 1) {
                        detach(strip);
                        continue;
                    }
                }
                const offset = strip.slip**2;
                ctx.save();
                ctx.translate(strip.direction*7*offset, 5*offset);
                for (const shadow of [true,false]) {
                    ctx.beginPath();
                    for (const p of strip.points) ctx.lineTo(p.x,p.y-p.depth);
                    for (let i = 32; i >= 0; i--) {
                        const p = strip.points[i];
                        const edge = shadow ? Math.min(p.depth*.6,2.1+.7*Math.sin(i*.5)) : -p.depth*.15;
                        ctx.lineTo(p.x,p.y+edge);
                    }
                    ctx.closePath();
                    if (shadow) {
                        ctx.strokeStyle = "#998e7e88";
                        ctx.stroke();
                    }
                    ctx.fillStyle = shadow ? "#d5dce0" : "#fff";
                    ctx.fill();
                }
                ctx.restore();
            }
            ctx.restore();
        }

        function settle(x: number, radius: number) {
            if (time-sentAt < .85) return;
            const k = index(x);
            for (let j = -4; j <= 4; j++) {
                const i = k+j;
                if (i < 0 || i >= height.length) continue;
                const cap = 12+2.2*Math.sin(i*.081)+1.7*Math.cos(i*.23)+.84*Math.sin(i*.59);
                height[i] = Math.min(cap, height[i]+Math.exp(-j*j/7)*(.42+.78*radius));
            }
        }
        const index = (x: number) => clamp(Math.round(160*(x-left)/(right-left)),160);
        const at = (i: number) => left + (right-left)*i/160;
        const depth = (i: number) => height[i]*Math.min(1,i/5,(160-i)/5);
        function drawPile() {
            const elapsed = time-sentAt;
            if (elapsed < .85) {
                for (let i = 160; i >= 0; i--) {
                    if ((1-i/160)*.46 > elapsed || !height[i]) continue;
                    const h = depth(i);
                    for (let j = 0; j < h*.33; j++) {
                        particles.push({ x: at(i), y: top-random()*h, vx: -22-random()*98, vy: -38-random()*130,
                            radius: .55+random()*2.15, age: 0, life: .43+random()*.5 });
                    }
                    height[i] = 0;
                }
            }
            for (const shadow of [true,false]) {
                ctx.beginPath();
                for (let i = 0; i <= 160; i++) ctx.lineTo(at(i),top-depth(i));
                for (let i = 160; i >= 0; i--) {
                    ctx.lineTo(at(i),top+(shadow ? Math.min(depth(i),1.6+.6*Math.sin(i*.4)) : -depth(i)*.24));
                }
                ctx.closePath();
                ctx.fillStyle = shadow ? "#c7c5bf" : "#fff";
                ctx.fill();
            }
        }
        const flake = document.createElement("canvas");
        flake.width = flake.height = 32;
        const brush = flake.getContext("2d")!;
        const gradient = brush.createRadialGradient(16,14,1,16,16,16);
        gradient.addColorStop(0,"#fff");
        gradient.addColorStop(.38,"#f6f6f3");
        gradient.addColorStop(.6,"#c4c0b977");
        gradient.addColorStop(1,"#b1aea800");
        brush.fillStyle = gradient;
        brush.fillRect(0,0,32,32);
        function dust(x:number, y:number, r:number) {
            ctx.drawImage(flake,x-r*1.6,y-r*1.6,r*3.2,r*3.2);
        }
        function animate(dt: number) {
            time += dt;
            for (const f of flakes) {
                const oldY = f.y;
                const phase = f.phase + time*(.67+f.z*.32);
                f.x += dt*(12*Math.cos(time*.62)+Math.sin(phase)*14);
                f.y += dt*(f.speed+6*Math.sin(phase*2));
                const hit = f.x >= left && f.x <= right && f.y >= top-depth(index(f.x))-f.radius*.55;
                if (catchFlake(f,oldY)) Object.assign(f,spawn(false));
                else if (hit || f.y > top+2 || f.x < 0 || f.x > width) {
                    if (hit) settle(f.x,f.radius);
                    Object.assign(f,spawn(false));
                } else {
                    ctx.globalAlpha = .24+.29*f.z;
                    dust(f.x,f.y,f.radius);
                }
            }
            ctx.globalAlpha = 1;
            if (scale) drawTreeSnow(dt);
            drawPile();
            for (let i = particles.length-1; i >= 0; i--) {
                const p = particles[i];
                p.age += dt;
                p.x += p.vx*dt;
                p.y += p.vy*dt;
                p.vy += (p.life ? 230 : 440)*dt;
                const overInput = p.x >= left && p.x <= right;
                if ((p.life && p.age >= p.life) || p.y >= top-(overInput ? depth(index(p.x)) : 0)) {
                    if (!p.life && overInput) settle(p.x,p.radius*.45);
                    particles.splice(i,1);
                    continue;
                }
                ctx.globalAlpha = p.life ? 1-p.age/p.life : .9;
                dust(p.x,p.y,p.radius);
            }
            ctx.globalAlpha = 1;
        }

        const scroll = main.querySelector<HTMLElement>('[data-aipp-slot="chat-conversation-scroll"]');
        let hint: HTMLElement | null = null;
        const root = document.documentElement;
        const motion = matchMedia("(prefers-reduced-motion: reduce)");

        function paint(now: number) {
            frame = 0;
            if (!active || !visible || document.hidden || !width) return;
            if (snow) frame = requestAnimationFrame(paint);
            if (last && now-last < 30 && snow) return;
            const dt = last ? Math.min(.065,(now-last)/1000) : 0;
            last = now;
            ctx.clearRect(0,0,width,top+5);
            if (scale) ctx.drawImage(art,treeX,treeY,241*scale,370*scale);
            if (snow) animate(dt);
        }

        function layout() {
            cancelAnimationFrame(frame);
            frame = last = 0;
            active = root.matches(".theme-" + theme + ":not(.dark)");
            canvas.hidden = !active;
            if (!active) return;
            snow = (localStorage.getItem(preference) ?? (motion.matches ? "off" : "on")) === "on";
            const box = capsule.getBoundingClientRect();
            const base = input.getBoundingClientRect();
            const viewport = (scroll ?? main).getBoundingClientRect();
            const origin = viewport.top;
            width = viewport.width;
            top = box.top-origin;
            const inset = Math.min(20,box.width/5);
            left = box.left-viewport.left+inset;
            right = box.right-viewport.left-inset;
            if (!width || top <= 0 || right <= left) {
                width = 0;
                canvas.hidden = true;
                return;
            }
            const ratio = Math.min(2,window.devicePixelRatio || 1);
            const w = Math.ceil(width*ratio), h = Math.ceil((top+5)*ratio);
            if (canvas.width !== w || canvas.height !== h) {
                canvas.width = w;
                canvas.height = h;
                ctx.setTransform(ratio,0,0,ratio,0,0);
            }
            const clearance = Math.ceil(viewport.bottom-box.top+20) + "px";
            if (main.style.getPropertyValue("--crayon-clearance") !== clearance) {
                main.style.setProperty("--crayon-clearance",clearance);
            }
            Object.assign(canvas.style, {
                top: origin-base.top+"px", left: viewport.left-base.left+"px",
                width: width+"px", height: top+5+"px"
            });
            const next = main.querySelector<HTMLElement>('[data-aipp-slot="chat-new-conversation-hint"]');
            if (hint !== next) {
                if (hint) sizes.unobserve(hint);
                hint = next;
                if (hint) sizes.observe(hint);
            }
            const empty = main.dataset.chatEmpty === "true";
            if (hint) {
                // Only draw into the free space above the keyboard hints.
                const content = hint.firstElementChild;
                const reserved = content ? content.getBoundingClientRect().top - hint.getBoundingClientRect().top : 0;
                treeY = hint.getBoundingClientRect().top-origin;
                scale = Math.max(0, Math.min((reserved-6)/370, width/300, (top-treeY-12)/370));
                treeX = (width-241*scale)/2;
            } else if (empty) {
                scale = Math.max(0, Math.min(1,(top-92)/370,width/340));
                treeX = (width-241*scale)/2;
                treeY = (top-370*scale)/2+16;
            } else {
                scale = Math.max(0,Math.min(.18,(box.left-viewport.left-18)/241,(top-15)/370));
                treeX = 8;
                treeY = top-370*scale+4;
            }
            if (snow && !flakes.length) {
                flakes = Array.from({length: Math.min(250,Math.round(width*top/1900)+18)}, () => spawn(true));
            }
            paint(performance.now());
        }
        function onSend() {
            if (active && visible && snow && !document.hidden) sentAt = time;
        }
        const sizes = new ResizeObserver(layout);
        [main, input, capsule].forEach(element => sizes.observe(element));
        if (scroll) sizes.observe(scroll);
        const changes = new MutationObserver(layout);
        changes.observe(root,{attributes:true,attributeFilter:["class"]});
        changes.observe(main,{attributes:true,attributeFilter:["data-chat-empty"]});
        // Only direct children change when replacing the start page with the transcript.
        if (scroll) changes.observe(scroll,{childList:true});
        const visibility = new IntersectionObserver(entries => {
            visible = entries[0].isIntersecting;
            layout();
        });
        visibility.observe(main);
        function scrollHint() {
            if (hint) layout();
        }
        function preferenceChanged(e: StorageEvent) {
            if (e.key === preference) layout();
        }
        scroll?.addEventListener("scroll",scrollHint);
        input.addEventListener("aipp:input-sent",onSend);
        document.addEventListener("visibilitychange",layout);
        motion.addEventListener("change",layout);
        window.addEventListener("storage",preferenceChanged);
        window.addEventListener(preference,layout);
        layout();
        return () => {
            active = visible = false;
            cancelAnimationFrame(frame);
            sizes.disconnect();
            changes.disconnect();
            visibility.disconnect();
            main.style.removeProperty("--crayon-clearance");
            scroll?.removeEventListener("scroll",scrollHint);
            input.removeEventListener("aipp:input-sent",onSend);
            document.removeEventListener("visibilitychange",layout);
            motion.removeEventListener("change",layout);
            window.removeEventListener("storage",preferenceChanged);
            window.removeEventListener(preference,layout);
        };
    }

    const Decoration = React.memo(function Decoration() {
        const ref = React.useRef<HTMLCanvasElement>(null);
        React.useLayoutEffect(() => {
            const canvas = ref.current!;
            const main = canvas.closest<HTMLElement>('[data-theme-slot="chat-main"]');
            const input = canvas.closest<HTMLElement>('[data-theme-slot="input-area"]');
            const capsule = input?.querySelector<HTMLElement>('[data-theme-slot="input-area-container"]');
            if (main && input && capsule) return scene(canvas,main,capsule,input);
        }, []);
        return React.createElement("canvas", { ref, "aria-hidden": true, className: "crayon-snow",
            style: { position: "absolute", pointerEvents: "none", zIndex: 1 } });
    });

    function SnowSetting() {
        const [enabled, setEnabled] = React.useState(() =>
            (localStorage.getItem(preference) ?? (matchMedia("(prefers-reduced-motion: reduce)").matches ? "off" : "on")) === "on");
        return React.createElement("label", {className:"flex items-center gap-2 p-3"},
            React.createElement("input", {
                type: "checkbox", checked: enabled,
                onChange: () => {
                    localStorage.setItem(preference,enabled ? "off" : "on");
                    setEnabled(!enabled);
                    window.dispatchEvent(new Event(preference));
                }
            }), "聊天窗口落雪和积雪动画（关闭后保留圣诞树）");
    }

    class CrayonChristmas implements AippPlugin {
        onPluginLoad(api: SystemApi) {
            api.registerTheme({
                id: theme, label: "蜡笔圣诞", mode: "light",
                description: "奶油纸上的丝带圣诞树。雪落在树梢和输入框上，发送消息时轻轻吹散。",
                variables: {
                    background: "48 54% 96%", foreground: "22 28% 21%",
                    card: "48 68% 98%", "card-foreground": "22 28% 21%",
                    popover: "48 68% 98%", "popover-foreground": "22 28% 21%",
                    primary: "8 57% 39%", "primary-foreground": "48 70% 98%",
                    action: "8 57% 39%", "action-foreground": "48 70% 98%",
                    secondary: "30 45% 90%", "secondary-foreground": "14 42% 25%",
                    muted: "40 38% 92%", "muted-foreground": "23 17% 38%",
                    accent: "44 42% 89%", "accent-foreground": "133 24% 24%",
                    border: "35 30% 82%", input: "35 27% 76%", ring: "8 51% 44%",
                    icon: "22 22% 36%", "icon-selected": "8 57% 39%",
                    sidebar: "43 46% 93%", "sidebar-foreground": "22 28% 21%",
                    "sidebar-primary": "8 57% 39%", "sidebar-primary-foreground": "48 70% 98%",
                    "sidebar-accent": "36 43% 87%", "sidebar-accent-foreground": "14 45% 26%",
                    "sidebar-border": "35 30% 82%", "sidebar-ring": "8 51% 44%"
                },
                extraCss: `
:scope [data-theme-slot="chat-main"]:has(.crayon-snow) {
  background-color: #faf8ee;
  background-image: radial-gradient(#82553214 .55px,transparent .8px), radial-gradient(#81542b10 .5px,transparent .8px);
  background-size: 13px 17px, 19px 11px;
  background-position: 0 0, 6px 3px;
}
:scope [data-theme-slot="chat-main"]:has(.crayon-snow) [data-aipp-slot="chat-conversation-scroll"]:has([data-aipp-slot="chat-new-conversation"]) {
  padding-bottom: var(--crayon-clearance, 140px);
}
:scope [data-theme-slot="chat-main"]:has(.crayon-snow) [data-aipp-slot="chat-new-conversation"] {
  min-height: 0;
  flex: 1 0 100%;
}
:scope [data-theme-slot="chat-main"]:has(.crayon-snow) [data-aipp-slot="chat-new-conversation-hint"] {
  display: flex;
  flex: 0 1 415px;
  flex-direction: column;
  justify-content: flex-end;
  min-height: min-content;
}
:scope [data-theme-slot="input-area-container"] {
  background-color: #fffef9;
  border-color: #d2bfaa;
  opacity: 1;
}
:scope [data-theme-slot="input-area-container"]:focus-within { border-color: #a65a44; }
:scope .user-message { color: #653224; background-color: #f2e7db; }
`
            });
        }
        renderSlot(id: string) {
            return id === "crayon-snow" ? React.createElement(Decoration) : null;
        }
        renderView(id: string) {
            return id === "crayon-settings" ? React.createElement(SnowSetting) : null;
        }
    }
    (window as any)["crayon-christmas-theme-plugin"] = CrayonChristmas;
})();
