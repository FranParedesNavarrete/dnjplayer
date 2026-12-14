import adapter from '@sveltejs/adapter-static';

/** @type {import('@sveltejs/kit').Config} */
const config = {
	kit: {
		adapter: adapter({
			fallback: 'index.html'
		})
	},
	vitePlugin: {
		// Linux, solo en `vite dev`: el módulo CSS virtual de Player.svelte llegaba
		// como el .svelte sin compilar ("failed to load virtual css module") en
		// cada arranque en frío, y el reproductor quedaba sin estilos (0 px de
		// alto). Inyectar el CSS desde el JS del componente evita ese módulo. El
		// build de producción sigue extrayendo el CSS a ficheros.
		emitCss: !(process.platform === 'linux' && process.env.NODE_ENV !== 'production')
	}
};

export default config;
