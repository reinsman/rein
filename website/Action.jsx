// Console graph controls without the desktop application's UI dependencies.
export function Action({ label, children, onClick }) {
  return (
    <button aria-label={label} onClick={onClick}>
      {children}
    </button>
  );
}
