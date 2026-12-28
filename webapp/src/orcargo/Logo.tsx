import dark from "../../../assets/logo/orcargo-logo-horizontal-dark.svg?raw";
import light from "../../../assets/logo/orcargo-logo-horizontal-light.svg?raw";
import s from "./page.module.css";

const lightLogo = `data:image/svg+xml,${encodeURIComponent(light)}`;
const darkLogo = `data:image/svg+xml,${encodeURIComponent(dark)}`;

export function Logo() {
  return (
    <span className={s.logo} role="img" aria-label="Orcargo">
      <img className={s.logoLight} src={lightLogo} alt="" />
      <img className={s.logoDark} src={darkLogo} alt="" />
    </span>
  );
}
