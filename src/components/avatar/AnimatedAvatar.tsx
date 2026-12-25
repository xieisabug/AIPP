import { useEffect, useId, useRef, useState } from "react";
import { AnimatePresence, motion, useMotionValue, useSpring, useTransform } from "motion/react";
import type { ButlerAppearance } from "@/components/butler/butlerAppearance";
import { actionDuration, actionDurations, avatarDefinitions, type AvatarAction, type AvatarDefinition, type AvatarState } from "./avatarDefinition";
import { useAvatarRegistrySnapshot } from "./avatarRegistry";
import { DeclarativeArtwork, formatVectorTransform, type VectorColorPalette, type VectorLayer } from "./DeclarativeArtwork";
import { BaseballCapArtwork, CrownArtwork, HeadphonesArtwork, BlushArtwork, BowBellArtwork, GlassesArtwork, HatArtwork, FlowerArtwork, SunglassesArtwork, ThickBrowsArtwork } from "./AvatarAccessories";
import { useAvatarMotion, type AvatarActionRequest } from "./useAvatarMotion";
import { useAvatarPerformance } from "./useAvatarPerformance";
import { WhaleRiceMeal } from "./WhaleRiceMeal";
import { MustacheArtwork, BandageArtwork, EyepatchStrap, EyepatchArtwork, RotorArtwork, SproutArtwork, NightcapArtwork } from "./PlayfulAccessories";
import AvatarEye from "./AvatarEye";
import { SvgPose } from "./SvgPose";
import { ConfettiOverlay, MorphParts } from "./AvatarEffects";
import { BODY_RADIUS } from "./avatarMorphs";

export interface AnimatedAvatarProps {
    appearance: ButlerAppearance;
    /** 仅用于插件中心等预览场景，允许在插件未启用时直接预览未注册的形象定义。 */
    definitionOverride?: AvatarDefinition;
    size?: number;
    /** 紧凑模式：保留紧凑裁切与小幅度动作，即使尺寸放大到 48px 以上也不切换成全幅预览模式。 */
    compact?: boolean;
    animated?: boolean;
    state?: AvatarState;
    actionRequest?: AvatarActionRequest;
}

/** 情绪态触发时顺带联动的已佩戴配饰动作（例如得意时扶皇冠、好奇时推墨镜、困倦时戴睡帽打瞌睡）。 */
const MOOD_ACCESSORY_ACTIONS: Partial<Record<AvatarState, readonly AvatarAction[]>> = {
    proud: ["straighten-crown", "hat"],
    curious: ["peer", "glasses", "raise-brow"],
    suspicious: ["peer", "glasses", "raise-brow"],
    surprised: ["peer", "raise-brow", "hat"],
    confused: ["raise-brow", "glasses"],
    excited: ["fly", "butterfly", "jingle", "sprout-sway"],
    playful: ["butterfly", "jingle", "twirl", "hat"],
    celebrate: ["fly", "butterfly", "jingle", "straighten-crown"],
    laughing: ["jingle", "butterfly", "twirl"],
    bouncing: ["fly", "jingle", "sprout-sway"],
    happy: ["twirl", "sprout-sway", "blush"],
    approving: ["hat", "glasses", "straighten-crown"],
    humming: ["listen", "sprout-sway", "jingle"],
    shy: ["blush"],
    drowsy: ["doze"],
    bored: ["doze"],
};

// 皇冠滑歪停住 → 双眼抬起并注视 → 歪头扶正 → 回摆停稳。
const crownTiming = { duration: actionDurations["straighten-crown"] / 1000, times: [0, 0.20, 0.32, 0.43, 0.60, 0.75, 0.86, 0.94, 1], ease: "easeInOut" as const };
const smoothstep = (a: number, b: number, x: number) => { const t = Math.max(0, Math.min(1, (x - a) / (b - a))); return t * t * (3 - 2 * t); };
/** 圆核与装饰的颜色：黑白（品牌默认）形象跟随前景色，保证深浅主题下都看得见；彩色形象沿用外圈色。 */
export const coreColorOf = (appearance: ButlerAppearance) => /^#(000000|ffffff)$/i.test(appearance.colors.secondary) ? "currentColor" : appearance.colors.secondary;

function renderClipShapes(layers: VectorLayer[]) {
    return layers.map((layer, index) => {
        const transform = formatVectorTransform(layer.transform);
        switch (layer.type) {
            case "path":
                return layer.d ? <path key={index} d={layer.d} transform={transform} /> : null;
            case "rect":
                return <rect key={index} x={layer.x ?? 0} y={layer.y ?? 0} width={layer.width ?? 0} height={layer.height ?? 0} rx={layer.rx} ry={layer.ry} transform={transform} />;
            case "circle":
                return <circle key={index} cx={layer.cx ?? 0} cy={layer.cy ?? 0} r={layer.r ?? 0} transform={transform} />;
            case "ellipse":
                return <ellipse key={index} cx={layer.cx ?? 0} cy={layer.cy ?? 0} rx={layer.rx ?? 0} ry={layer.ry ?? 0} transform={transform} />;
            default:
                return null;
        }
    });
}

export default function AnimatedAvatar({ appearance, definitionOverride, size = 32, compact, animated = false, state = "idle", actionRequest }: AnimatedAvatarProps) {
    const registry = useAvatarRegistrySnapshot();
    const matchedDefinition = definitionOverride ?? registry.avatarMap.get(appearance.shape);
    const definition = matchedDefinition ?? avatarDefinitions.pebble;
    const isFallbackShape = !matchedDefinition;

    const id = useId().replace(/:/g, "");
    const ref = useRef<HTMLSpanElement>(null);
    const { active, focused, action: externalAction, sequence: externalSequence } = useAvatarMotion(ref, animated && appearance.motion, state, actionRequest, `${appearance.accessories.eyes}-${appearance.accessories.head}`, appearance.shape);
    const full = !(compact ?? size < 48);
    const performance = useAvatarPerformance(externalAction ? "idle" : state, active, !full, id, focused ? 30 : 15);
    const v = performance.values;
    const m = performance.morph;

    const faceItem = definition.capabilities.includes("eyes") ? appearance.accessories.eyes : null;
    const headItem = definition.capabilities.includes("headwear") ? appearance.accessories.head : null;
    const faceEntry = faceItem ? registry.accessoryMap.get(faceItem) : undefined;
    const headEntry = headItem ? registry.accessoryMap.get(headItem) : undefined;
    const pluginFaceAcc = faceEntry?.slot === "eyes" ? faceEntry.plugin : undefined;
    const pluginHeadAcc = headEntry?.slot === "head" ? headEntry.plugin : undefined;

    // Summary AI 切入匹配情绪态时，按情绪语义顺带联动已佩戴配饰的专属动作（冷却 10s，外部 actionRequest 优先）。
    const [autoAction, setAutoAction] = useState<{ action: AvatarAction; sequence: number } | null>(null);
    const lastAutoActionAt = useRef(0);
    const faceAction = faceEntry?.action ?? null;
    const headAction = headEntry?.action ?? null;
    useEffect(() => {
        setAutoAction(null);
        if (!active || externalAction || actionRequest) return;
        const candidates = MOOD_ACCESSORY_ACTIONS[state];
        if (!candidates?.length) return;
        const equipped = [faceAction, headAction].filter((item): item is AvatarAction => item !== null);
        const matched = candidates.find(candidate => equipped.includes(candidate));
        if (!matched) return;
        if (Date.now() - lastAutoActionAt.current < 10000) return;
        let clearTimer: ReturnType<typeof setTimeout> | undefined;
        const startTimer = setTimeout(() => {
            lastAutoActionAt.current = Date.now();
            setAutoAction(prev => ({ action: matched, sequence: (prev?.sequence ?? 0) + 1 }));
            clearTimer = setTimeout(() => setAutoAction(null), actionDuration(matched, appearance.shape));
        }, 350);
        return () => { clearTimeout(startTimer); clearTimeout(clearTimer); };
    }, [active, externalAction, actionRequest, state, faceAction, headAction, appearance.shape]);
    const action = externalAction ?? (active ? autoAction?.action ?? null : null);
    const sequence = externalAction ? externalSequence : (autoAction?.sequence ?? 0);

    const glasses = faceItem === "round-glasses" || pluginFaceAcc?.action === "glasses";
    const hat = headItem === "beret" || headItem === "baseball-cap" || headItem === "baseball-cap-left" || pluginHeadAcc?.action === "hat";

    // 与当前画幅中心对齐，佩戴头饰不改变身体的位置或大小。
    const morphCenterY = full ? 210 : 255;
    // 身体原地缩成圆核；绕竖轴的转身用 cos(spin) 压缩横向，半程正好侧对观众。
    const bodyScaleX = useTransform(() => v.sx.get()*v.zoom.get()*Math.cos(v.yaw.get()*0.45*Math.PI/180)*m.scale.get()*m.sx.get()*Math.cos(m.spin.get()));
    const bodyScaleY = useTransform(() => v.sy.get()*v.zoom.get()*m.scale.get()*m.sy.get());
    const bodyX = useTransform(() => v.x.get()+m.dx.get());
    const bodyY = useTransform(() => v.y.get()+m.dy.get()+(morphCenterY-255)*m.amount.get());
    const bodyTransform = { x: bodyX, y: bodyY, rotate: v.roll, scaleX: bodyScaleX, scaleY: bodyScaleY, opacity: m.opacity };
    // 形象 ⇄ 圆盘在转到侧面（amount≈0.5）时交接，交接瞬间几乎看不见，读起来就是「转身变形」。
    const logoOpacity = useTransform(() => 1-smoothstep(0.4, 0.6, m.amount.get()));
    const discOpacity = useTransform(() => smoothstep(0.4, 0.6, m.amount.get()));
    const eyeOpacity = useTransform(() => Math.max(0, 1-m.amount.get()*2.2));
    const currentWeight = useTransform(() => m.amount.get()*(performance.outgoing ? m.swap.get() : 1));
    const outgoingWeight = useTransform(() => m.amount.get()*(1-m.swap.get()));
    const confettiOpacity = useTransform((): number => active ? 1 : 0);
    const targetX = useMotionValue(0);
    const targetY = useMotionValue(0);
    const gazeX = useSpring(targetX, { stiffness: 150, damping: 22 });
    const gazeY = useSpring(targetY, { stiffness: 150, damping: 22 });
    useEffect(() => {
        if (!active) { targetX.set(0); targetY.set(0); gazeX.jump(0); gazeY.jump(0); }
    }, [active, targetX, targetY, gazeX, gazeY]);
    // 转身起步时眼睛先往转向一侧滑，给出方向感（随后眼睛淡出）。
    const faceX = useTransform(() => Math.sin(v.yaw.get()*Math.PI/180)*28 + Math.sin(m.spin.get())*40 + gazeX.get() + v.gazeX.get());
    const faceY = useTransform(() => v.pitch.get()*0.55 + gazeY.get() + v.gazeY.get());
    const performing = (name: AvatarAction, equipped: boolean) => active && equipped && action === name;
    const takingGlasses = performing("glasses", glasses);
    const hatTilt = headItem === "baseball-cap-left" ? 15 : -15;
    const correctingCrown = (headItem === "crown" || pluginHeadAcc?.action === "straighten-crown") && action === "straighten-crown";
    const tippingHat = performing("hat", hat);
    const peering = performing("peer", faceItem === "sunglasses" || pluginFaceAcc?.action === "peer");
    const blushing = performing("blush", faceItem === "blush" || pluginFaceAcc?.action === "blush");
    const jingling = performing("jingle", headItem === "bow-bell" || pluginHeadAcc?.action === "jingle");
    const fluttering = performing("butterfly", headItem === "flower" || pluginHeadAcc?.action === "butterfly");
    const twirling = performing("twirl", faceItem === "mustache" || pluginFaceAcc?.action === "twirl");
    const flying = performing("fly", headItem === "rotor" || pluginHeadAcc?.action === "fly");
    const swayingSprout = performing("sprout-sway", headItem === "sprout" || pluginHeadAcc?.action === "sprout-sway");
    const dozing = performing("doze", headItem === "nightcap" || pluginHeadAcc?.action === "doze");
    const smiling = twirling || action === "smile" || action === "glasses" || blushing || fluttering;
    const blinking = action === "blink";
    // 装饰动作带动整个身体：摇头晃铃铛、害羞地扭一扭。
    const listening = performing("listen", headItem === "headphones" || pluginHeadAcc?.action === "listen");
    const sway = correctingCrown ? { rotate: [0, 0, 0, 0, 0, -8, 3, -1, 0] } : listening ? { rotate: [0, -5, 4, -5, 4, 0] } : jingling ? { rotate: [0, -11, 10, -9, 8, -5, 3, 0] } : blushing ? { rotate: [0, -5, 4, -4, 3, 0] } : { rotate: 0 };
    const swayTransition = correctingCrown ? crownTiming : listening ? { duration: 1.6, ease: "easeInOut" as const } : jingling ? { duration: 1.7, ease: "easeInOut" as const } : blushing ? { duration: 2, ease: "easeInOut" as const } : { duration: 0.25 };
    const face = definition.face;
    const blossom = definition.id === "blossom";
    const codingFace = blossom && active && performance.playingState === "coding";
    const faceColor = definition.faceColorSlot === "white"
        ? "#FFFFFF"
        : definition.faceColorSlot === "primary"
            ? appearance.colors.primary
            : definition.faceColorSlot === "secondary"
                ? appearance.colors.secondary
                : definition.colorLabels.primary ? appearance.colors.primary : appearance.colors.secondary;
    const coreColor = coreColorOf(appearance);
    const palette: VectorColorPalette = {
        primary: appearance.colors.primary,
        secondary: appearance.colors.secondary,
        core: coreColor,
    };
    const dock = definition.propDock;
    const glassesPose = takingGlasses ? {
        x: [face.x, face.x + 12, dock.x, dock.x, face.x],
        y: [face.y, face.y - 24, dock.y, dock.y, face.y],
        rotate: [0, -5, dock.rotation ?? -28, dock.rotation ?? -28, 0],
        scale: [face.scale, face.scale * 1.08, dock.scale, dock.scale, face.scale],
    } : { x: face.x, y: face.y, rotate: 0, scale: face.scale };

    const eyes = (faceItem === "eyepatch" ? [-1] : [-1, 1]).map(side => <AvatarEye key={side} side={side} open={side < 0 ? v.left : v.right} happy={v.happy} sad={v.sad} yaw={v.yaw} tilt={v.tilt}
        blink={blinking} forceSmile={smiling} squint={peering} squeeze={jingling} color={faceColor} inkColor={definition.eyeColor} scale={definition.eyeScale} />);
    const eyePair = dozing ? <SvgPose pose={{ scaleY: [1, .65, .08, .08, 1.12, 1] }}
        transition={{ duration: 2, times: [0, .25, .48, .64, .72, 1] }}>{eyes}</SvgPose> : correctingCrown ? <SvgPose key={sequence} data-avatar-gaze="crown" pose={{
        x: [0, 0, 0, 13, 13, 8, 0, 0, 0],
        y: [0, 0, 0, -18, -18, -10, 0, 0, 0],
    }} transition={crownTiming}>{eyes}</SvgPose> : blossom ? <g opacity={codingFace ? 0 : 1} className="transition-opacity duration-150 motion-reduce:transition-none">{eyes}</g> : eyes;

    const renderPluginHeadAccessory = () => {
        if (!pluginHeadAcc) return null;
        const artwork = <DeclarativeArtwork layers={pluginHeadAcc.layers} palette={palette} />;
        let anchorTransform = `translate(${definition.crown.x} ${definition.crown.y}) scale(${definition.crown.scale})`;
        if (pluginHeadAcc.anchor === "headphones") {
            anchorTransform = `translate(${definition.headphones.x} ${definition.headphones.y}) scale(${definition.headphones.scale} ${definition.headphones.scaleY ?? definition.headphones.scale})`;
        } else if (pluginHeadAcc.anchor === "clip") {
            anchorTransform = `translate(${definition.clip.x} ${definition.clip.y}) rotate(${definition.clip.rotation ?? 0}) scale(${definition.clip.scale})`;
        }
        if (pluginHeadAcc.action === "hat") {
            return <g transform={anchorTransform}>
                <motion.g data-avatar-accessory={pluginHeadAcc.id} initial={false}
                    animate={{ y: tippingHat ? [0, -32, -32, 0] : 0, rotate: tippingHat ? [0, hatTilt, hatTilt, 0] : 0 }}
                    style={{ transformOrigin: "0px 0px" }} transition={{ duration: tippingHat ? 1.5 : 0, ease: "easeInOut" }}>
                    {artwork}
                </motion.g>
            </g>;
        }
        if (pluginHeadAcc.action === "straighten-crown") {
            return <g data-avatar-accessory={pluginHeadAcc.id} transform={anchorTransform}>
                <SvgPose pose={{ rotate: correctingCrown ? [0, 30, 30, 30, 30, -5, 3, -1, 0] : 0 }}
                    transition={correctingCrown ? crownTiming : { duration: 0.12 }}>
                    {artwork}
                </SvgPose>
            </g>;
        }
        return <g data-avatar-accessory={pluginHeadAcc.id} transform={anchorTransform}>{artwork}</g>;
    };

    return <span ref={ref} aria-hidden="true" data-avatar-shape={appearance.shape} data-avatar-fallback={isFallbackShape || undefined} data-avatar-state={performance.playingState}
        data-avatar-action={action ?? "none"} data-avatar-active={active}
        className="relative inline-flex shrink-0 items-center justify-center" style={{ width: size, height: size }}
        onPointerLeave={() => { targetX.set(0); targetY.set(0); }}
        onPointerMove={event => {
            if (!active || !full) return;
            const rect = event.currentTarget.getBoundingClientRect();
            targetX.set(Math.max(-9, Math.min(9, (event.clientX - rect.left - rect.width / 2) / rect.width * 18)));
            targetY.set(Math.max(-6, Math.min(6, (event.clientY - rect.top - rect.height / 2) / rect.height * 12)));
        }}>
        <svg viewBox={full ? "-55 -100 620 620" : "-12 -12 534 534"} className="h-full w-full overflow-visible" focusable="false">
            <g transform="translate(255 255)">
                {/* 共用动作，分开缩放。透明的头像和配饰仍会改变 SVG fill-box 的中心。 */}
                {performance.kind && <motion.g data-avatar-core="" style={bodyTransform}>
                    <motion.circle r={BODY_RADIUS} fill={coreColor} style={{ opacity: discOpacity }} />
                </motion.g>}
                <motion.g style={{ ...bodyTransform, transformOrigin: "0px 0px" }}>
                    <motion.g style={{ opacity: logoOpacity }}><g transform="translate(0 140)">
                    <SvgPose pose={flying ? { y: [0, 0, -24, -24, 0, 0] } : dozing ? { rotate: [0, 3, 9, 9, -5, 0] } :
                        swayingSprout ? { rotate: [0, -5, 4, 0] } : { y: 0, ...sway }}
                        transition={flying ? { duration: 1.8, times: [0, .32, .53, .85, .97, 1] } : dozing ? { duration: 2, times: [0, .25, .48, .64, .72, 1] } :
                            swayingSprout ? { duration: 0.8 } : swayTransition}><g transform={`translate(0 -140) scale(${definition.artworkScale ?? 1}) translate(-255 -255)`}>
                        {definition.vectorParts && definition.vectorParts.length > 0
                            ? <DeclarativeArtwork layers={definition.vectorParts} palette={palette} />
                            : definition.parts.map((part, index) => {
                                const fill = part.color === "white" ? "#FFFFFF" : appearance.colors[part.color];
                                const whiteEdge = !!part.whiteEdge && fill.toUpperCase() === "#FFFFFF";
                                const stroke = whiteEdge ? "#E4E4E4" : part.outlineWidth ? appearance.colors.secondary : undefined;
                                return <path key={`${part.color}-${index}`} d={part.path} fill={fill} stroke={stroke}
                                    strokeWidth={whiteEdge ? 1 : part.outlineWidth} strokeLinejoin="round"
                                    vectorEffect={whiteEdge ? "non-scaling-stroke" : undefined} />;
                            })}
                        {faceItem === "eyepatch" && <g>
                            <defs><clipPath id={`${id}-strap`}>
                                {definition.vectorParts && definition.vectorParts.length > 0
                                    ? renderClipShapes(definition.vectorParts)
                                    : definition.parts.map((part, index) => <path key={`${part.color}-${index}`} d={part.path} />)}
                            </clipPath></defs>
                            <g clipPath={`url(#${id}-strap)`}>
                                <g transform={`translate(${face.x} ${face.y}) scale(${face.scale})`}><EyepatchStrap reach={600} /></g>
                            </g>
                        </g>}
                        {definition.id === "whale" && action === "smile" && <WhaleRiceMeal key={sequence} bodyColor={appearance.colors.secondary} />}
                        <g transform={`translate(${face.x} ${face.y}) scale(${face.scale})`}>
                            <motion.g style={{ x: faceX, y: faceY, opacity: eyeOpacity }}>
                                {blossom && <path data-avatar-expression="coding" opacity={codingFace ? 1 : 0}
                                    className="transition-opacity duration-150 motion-reduce:transition-none"
                                    d="M-57-23L-38 0L-57 23M17 21H69" fill="none" stroke={appearance.colors.secondary}
                                    strokeWidth="13" strokeLinecap="round" strokeLinejoin="round" />}
                                {eyePair}
                                {faceItem === "thick-brows" && <g data-avatar-accessory="thick-brows">
                                    <ThickBrowsArtwork raised={performing("raise-brow", true)} />
                                </g>}
                                {pluginFaceAcc && pluginFaceAcc.followGaze && pluginFaceAcc.action !== "glasses" && pluginFaceAcc.action !== "peer" && (
                                    <g data-avatar-accessory={pluginFaceAcc.id}>
                                        <DeclarativeArtwork layers={pluginFaceAcc.layers} palette={palette} />
                                    </g>
                                )}
                            </motion.g>
                            {faceItem === "mustache" && <g data-avatar-accessory="mustache"><MustacheArtwork playing={twirling} /></g>}
                            {faceItem === "bandage" && <g data-avatar-accessory="bandage"><BandageArtwork /></g>}
                            {faceItem === "eyepatch" && <g data-avatar-accessory="eyepatch"><EyepatchArtwork /></g>}
                            {faceItem === "blush" && <g data-avatar-accessory="blush"><BlushArtwork /></g>}
                            {faceItem === "sunglasses" && <SvgPose data-avatar-accessory="sunglasses" pose={peering ? { y: [0, 0, -130, -130, 0], rotate: [0, 0, -5, -5, 0] } : { y: 0, rotate: 0 }}
                                transition={peering ? { duration: 3, times: [0, 0.1, 0.3, 0.8, 0.95], ease: "easeInOut" } : { duration: 0.2 }}>
                                <SunglassesArtwork />
                            </SvgPose>}
                            {pluginFaceAcc && pluginFaceAcc.action === "peer" && (
                                <SvgPose data-avatar-accessory={pluginFaceAcc.id} pose={peering ? { y: [0, 0, -130, -130, 0], rotate: [0, 0, -5, -5, 0] } : { y: 0, rotate: 0 }}
                                    transition={peering ? { duration: 3, times: [0, 0.1, 0.3, 0.8, 0.95], ease: "easeInOut" } : { duration: 0.2 }}>
                                    <DeclarativeArtwork layers={pluginFaceAcc.layers} palette={palette} />
                                </SvgPose>
                            )}
                            {pluginFaceAcc && !pluginFaceAcc.followGaze && pluginFaceAcc.action !== "glasses" && pluginFaceAcc.action !== "peer" && (
                                <g data-avatar-accessory={pluginFaceAcc.id}>
                                    <DeclarativeArtwork layers={pluginFaceAcc.layers} palette={palette} />
                                </g>
                            )}
                        </g>
                        <AnimatePresence initial={false}>
                        {glasses && <motion.g key={pluginFaceAcc ? pluginFaceAcc.id : "glasses"} data-avatar-accessory={pluginFaceAcc ? pluginFaceAcc.id : "round-glasses"}
                            initial={active && full ? { x: dock.x, y: dock.y, scale: dock.scale, opacity: 0 } : false}
                            animate={{ ...glassesPose, opacity: 1 }} style={{ transformOrigin: "0px 0px" }}
                            exit={{ x: dock.x, y: dock.y, rotate: dock.rotation ?? -28, opacity: 0, transition: { duration: active && full ? 0.4 : 0 } }}
                            transition={{ duration: takingGlasses ? 2.4 : active && full ? 0.35 : 0, ...(takingGlasses ? { times: [0, 0.15, 0.42, 0.68, 1] } : {}), ease: "easeInOut" }}>
                            {pluginFaceAcc ? <DeclarativeArtwork layers={pluginFaceAcc.layers} palette={palette} /> : <GlassesArtwork />}
                        </motion.g>}
                        </AnimatePresence>
                        {(headItem === "rotor" || headItem === "sprout" || headItem === "nightcap") &&
                            <g data-avatar-accessory={headItem} transform={`translate(${definition.crown.x} ${definition.crown.y}) scale(${definition.crown.scale})`}>
                                {headItem === "rotor" && <RotorArtwork playing={flying} />}
                                {headItem === "sprout" && <SproutArtwork playing={swayingSprout} />}
                                {headItem === "nightcap" && <NightcapArtwork playing={dozing} />}
                            </g>}
                        {headItem === "crown" && <g data-avatar-accessory="crown" transform={`translate(${definition.crown.x} ${definition.crown.y}) scale(${definition.crown.scale})`}>
                            <SvgPose pose={{ rotate: correctingCrown ? [0, 30, 30, 30, 30, -5, 3, -1, 0] : 0 }}
                                transition={correctingCrown ? crownTiming : { duration: 0.12 }}>
                                <CrownArtwork />
                            </SvgPose>
                        </g>}
                        {(headItem === "beret" || headItem === "baseball-cap" || headItem === "baseball-cap-left") && <g transform={`translate(${definition.crown.x} ${definition.crown.y}) scale(${definition.crown.scale})`}>
                            <motion.g data-avatar-accessory={headItem} initial={false}
                                animate={{ y: tippingHat ? [0, -32, -32, 0] : 0, rotate: tippingHat ? [0, hatTilt, hatTilt, 0] : 0 }}
                                style={{ transformOrigin: "0px 0px" }} transition={{ duration: tippingHat ? 1.5 : 0, ease: "easeInOut" }}>
                                {headItem === "beret" && <HatArtwork />}
                                {(headItem === "baseball-cap" || headItem === "baseball-cap-left") && <BaseballCapArtwork reversed={headItem === "baseball-cap-left"} />}
                            </motion.g>
                        </g>}
                        {headItem === "headphones" && <g data-avatar-accessory="headphones"
                            transform={`translate(${definition.headphones.x} ${definition.headphones.y}) scale(${definition.headphones.scale} ${definition.headphones.scaleY ?? definition.headphones.scale})`}>
                            <HeadphonesArtwork />
                        </g>}
                        {headItem === "bow-bell" && <g data-avatar-accessory="bow-bell"
                            transform={`translate(${definition.clip.x} ${definition.clip.y}) rotate(${definition.clip.rotation ?? 0}) scale(${definition.clip.scale})`}>
                            <BowBellArtwork color={appearance.colors.primary} outline={coreColor} tilt={definition.clip.rotation} playing={jingling} />
                        </g>}
                        {headItem === "flower" && <g data-avatar-accessory="flower" transform={`translate(${definition.clip.x} ${definition.clip.y}) scale(${definition.clip.scale})`}>
                            <FlowerArtwork playing={fluttering} />
                        </g>}
                        {renderPluginHeadAccessory()}
                    </g></SvgPose>
                    </g></motion.g>
                </motion.g>
            </g>
            {active && <g transform={`translate(255 ${morphCenterY})`}>
                {performance.outgoing && <MorphParts key={`out-${performance.outgoing}`} kind={performance.outgoing} time={m.outgoingTime} weight={outgoingWeight} color={coreColor} />}
                {performance.kind && <MorphParts key={performance.kind} kind={performance.kind} time={m.kindTime} weight={currentWeight} color={coreColor} />}
                {performance.overlay && <g transform={full ? "translate(0 -30)" : "translate(0 -15) scale(0.85)"}><ConfettiOverlay time={performance.time} opacity={confettiOpacity} /></g>}
            </g>}
        </svg>
    </span>;
}
