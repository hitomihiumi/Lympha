use egui_wgpu::ScreenDescriptor;

pub struct UiLayer {
    renderer: egui_wgpu::Renderer,
}

impl UiLayer {
    pub fn new(device: &wgpu::Device, output_format: wgpu::TextureFormat) -> Self {
        Self {
            renderer: egui_wgpu::Renderer::new(
                device,
                output_format,
                egui_wgpu::RendererOptions {
                    msaa_samples: 1,
                    depth_stencil_format: None,
                    dithering: false,
                    predictable_texture_filtering: true,
                },
            ),
        }
    }

    pub fn update_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        id: egui::TextureId,
        delta: &epaint::ImageDelta,
    ) {
        self.renderer.update_texture(device, queue, id, delta);
    }

    pub fn free_texture(&mut self, id: egui::TextureId) {
        self.renderer.free_texture(&id);
    }

    pub fn update_buffers(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        prims: &[egui::ClippedPrimitive],
        screen: &ScreenDescriptor,
    ) {
        self.renderer
            .update_buffers(device, queue, encoder, prims, screen);
    }

    pub fn render(
        &self,
        pass: &mut wgpu::RenderPass<'static>,
        prims: &[egui::ClippedPrimitive],
        screen: &ScreenDescriptor,
    ) {
        self.renderer.render(pass, prims, screen);
    }
}
