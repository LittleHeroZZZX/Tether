import type { Transition } from 'framer-motion';

export const SPRING_PILL: Transition = {
  type: 'spring',
  stiffness: 520,
  damping: 38,
  mass: 0.75,
};

export const SPRING_CARD: Transition = {
  type: 'spring',
  stiffness: 420,
  damping: 34,
  mass: 0.85,
};

export const SPRING_MODAL: Transition = {
  type: 'spring',
  stiffness: 460,
  damping: 34,
  mass: 0.8,
};

export const SPRING_CHECK: Transition = {
  type: 'spring',
  stiffness: 600,
  damping: 26,
  mass: 0.55,
};

export const EASE_SWIFT: [number, number, number, number] = [0.16, 1, 0.3, 1];
