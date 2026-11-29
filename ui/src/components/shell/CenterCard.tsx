import { motion } from "motion/react";

/** Bloco centrado das telas de estado (sem conexão, versão errada, em breve). */
export function CenterCard({
  icon,
  title,
  body,
  children,
}: {
  icon: React.ReactNode;
  title: React.ReactNode;
  body: React.ReactNode;
  children?: React.ReactNode;
}) {
  return (
    <div className="grid h-full place-items-center overflow-y-auto p-8">
      <motion.section
        initial={{ opacity: 0, y: 8, scale: 0.985 }}
        animate={{ opacity: 1, y: 0, scale: 1 }}
        transition={{ duration: 0.28, ease: [0.2, 0, 0, 1] }}
        className="flex max-w-md flex-col items-center text-center"
      >
        <div className="mb-4 grid size-11 place-items-center rounded-xl border border-border bg-card shadow-[0_1px_0_rgb(255_255_255/0.04)_inset,0_8px_24px_rgb(0_0_0/0.35)]">
          {icon}
        </div>
        <h2 className="text-[15px] font-semibold tracking-[-0.01em] text-foreground">{title}</h2>
        <p className="mt-1.5 leading-relaxed text-pretty text-muted-foreground">{body}</p>
        {children}
      </motion.section>
    </div>
  );
}
