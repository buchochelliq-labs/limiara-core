// A signature as it is drawn: points in the space to sign, kept in memory
// only while the screen is open. What is sent is a picture of them, with no
// order, speed or pressure (ADR 0055 §8).

export type Point = {x: number; y: number};
export type Stroke = Point[];
export type Size = {width: number; height: number};

/** The most pixels a signature's picture has; the shell refuses more. */
export const PICTURE_MAX: Size = {width: 1200, height: 600};
/** How much is drawn, in points on the screen, before it is a mark and not a tap. */
const MARK_MIN = 12;
const LINE = 2.5;

/** Whether what was drawn is a mark. */
export function isMark(strokes: readonly Stroke[]): boolean {
  let drawn = 0;
  for (const stroke of strokes) for (let index = 1; index < stroke.length; index += 1) {
    drawn += Math.hypot(stroke[index].x - stroke[index - 1].x, stroke[index].y - stroke[index - 1].y);
  }
  return drawn >= MARK_MIN;
}

/** The size of the picture of a space of `size`: twice as fine where it fits. */
export function pictureSize({width, height}: Size): Size & {scale: number} {
  const scale = Math.min(2, PICTURE_MAX.width / Math.max(1, width), PICTURE_MAX.height / Math.max(1, height));
  return {width: Math.max(1, Math.floor(width * scale)), height: Math.max(1, Math.floor(height * scale)), scale};
}

/** The strokes in a space of another size, as large as before where they fit and never out of shape. */
export function fit(strokes: readonly Stroke[], from: Size, to: Size): Stroke[] {
  const scale = from.width > 0 && from.height > 0 ? Math.min(1, to.width / from.width, to.height / from.height) : 1;
  return strokes.map(stroke => stroke.map(({x, y}) => ({x: x * scale, y: y * scale})));
}

/** Draws the strokes on a canvas of their picture's size. Black on nothing, whatever the theme. */
export function draw(canvas: HTMLCanvasElement, strokes: readonly Stroke[], size: Size): void {
  const picture = pictureSize(size);
  if (canvas.width !== picture.width) canvas.width = picture.width;
  if (canvas.height !== picture.height) canvas.height = picture.height;
  const pen = canvas.getContext('2d');
  if (!pen) return;
  pen.setTransform(1, 0, 0, 1, 0, 0);
  pen.clearRect(0, 0, picture.width, picture.height);
  pen.setTransform(picture.scale, 0, 0, picture.scale, 0, 0);
  pen.strokeStyle = pen.fillStyle = '#000';
  pen.lineWidth = LINE;
  pen.lineCap = pen.lineJoin = 'round';
  for (const stroke of strokes) {
    pen.beginPath();
    stroke.forEach((point, index) => { if (index === 0) pen.moveTo(point.x, point.y); else pen.lineTo(point.x, point.y); });
    if (stroke.length === 1) { pen.arc(stroke[0].x, stroke[0].y, LINE / 2, 0, 2 * Math.PI); pen.fill(); } else pen.stroke();
  }
}

/** The picture as base64, or null when the canvas gives none. */
export function pictureOf(canvas: HTMLCanvasElement): string | null {
  const address = canvas.toDataURL('image/png');
  const start = 'data:image/png;base64,';
  return address.startsWith(start) ? address.slice(start.length) : null;
}
