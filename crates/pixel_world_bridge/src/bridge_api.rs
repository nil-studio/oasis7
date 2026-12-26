use super::*;

#[wasm_bindgen]
impl PixelWorldBridge {
    #[wasm_bindgen(constructor)]
    pub fn new(on_event: Function, on_fatal: Function) -> Self {
        Self {
            mounted: false,
            on_event,
            on_fatal,
        }
    }

    #[wasm_bindgen]
    pub fn mount(&mut self, canvas: HtmlCanvasElement, initial_render_state: JsValue) -> JsValue {
        let parsed_state = match parse_render_state(initial_render_state) {
            Ok(state) => state,
            Err(error) => return emit_fatal_payload(&error.as_string().unwrap_or_default()),
        };

        #[cfg(target_arch = "wasm32")]
        let (reusing_bound_webgl_canvas, webgl_bound_to_other_canvas) =
            BRIDGE_SHARED.with(|shared| {
                let shared = shared.borrow();
                let same = shared.booted
                    && shared
                        .bound_webgl_canvas
                        .as_ref()
                        .is_some_and(|bound| bound == &canvas);
                let other = shared.booted
                    && shared
                        .bound_webgl_canvas
                        .as_ref()
                        .is_some_and(|bound| bound != &canvas);
                (same, other)
            });
        #[cfg(not(target_arch = "wasm32"))]
        let (reusing_bound_webgl_canvas, webgl_bound_to_other_canvas) = (false, false);

        let detected_backend = if reusing_bound_webgl_canvas {
            Ok(canvas2d_backend::BackendMode::WebGl2)
        } else if webgl_bound_to_other_canvas {
            canvas2d_backend::detect_canvas2d_only(&canvas)
        } else {
            canvas2d_backend::detect_canvas_backend(&canvas)
        };
        let active_backend = match detected_backend {
            Ok(mode) => mode,
            Err(message) => return emit_fatal_payload(&message),
        };

        let canvas_id = if canvas.id().is_empty() {
            let generated = "pixel-world-embedded-runtime-canvas".to_string();
            canvas.set_id(&generated);
            generated
        } else {
            canvas.id()
        };
        let canvas_selector = format!("#{canvas_id}");

        let (should_boot, mount_epoch) = BRIDGE_SHARED.with(|shared| {
            let mut shared = shared.borrow_mut();
            shared.backend_mode = Some(active_backend);
            shared.canvas_selector = Some(canvas_selector.clone());
            shared.render_state = Some(parsed_state);
            shared.render_version += 1;
            shared.mount_epoch += 1;
            shared.mount_render_version = shared.render_version;
            shared.mounted = true;
            shared.on_event = Some(self.on_event.clone());
            shared.on_fatal = Some(self.on_fatal.clone());
            let should_boot =
                active_backend == canvas2d_backend::BackendMode::WebGl2 && !shared.booted;
            if should_boot {
                shared.booted = true;
            }
            #[cfg(target_arch = "wasm32")]
            {
                shared.active_canvas = Some(canvas.clone());
                if should_boot {
                    shared.bound_webgl_canvas = Some(canvas.clone());
                }
            }
            (should_boot, shared.mount_epoch)
        });

        self.mounted = true;

        if active_backend == canvas2d_backend::BackendMode::WebGl2 && should_boot {
            boot_bevy_app(canvas_selector);
        }

        let _ = emit_event_value(&json!({
            "type": "canvas_ready",
            "backend": active_backend.as_str(),
            "mount_epoch": mount_epoch,
        }));
        let _ = emit_camera_state(&CameraState::default());

        if active_backend == canvas2d_backend::BackendMode::Canvas2d {
            canvas2d_backend::boot_or_step();
        }

        let first_frame_presented = BRIDGE_SHARED
            .with(|shared| shared.borrow().presented_mount_epoch >= mount_epoch);

        js_value_from_serializable(&json!({
            "status": "ready",
            "backend": active_backend.as_str(),
            "mount_epoch": mount_epoch,
            "first_frame_presented": first_frame_presented,
        }))
        .unwrap_or_else(|_| status_value("ready"))
    }

    #[wasm_bindgen]
    pub fn update(&mut self, next_render_state: JsValue) -> JsValue {
        if !self.mounted {
            return status_value("detached");
        }
        let parsed_state = match parse_render_state(next_render_state) {
            Ok(state) => state,
            Err(error) => return emit_fatal_payload(&error.as_string().unwrap_or_default()),
        };
        BRIDGE_SHARED.with(|shared| {
            let mut shared = shared.borrow_mut();
            shared.render_state = Some(parsed_state);
            shared.render_version += 1;
        });
        canvas2d_backend::step_if_active();
        status_value("ready")
    }

    #[wasm_bindgen]
    pub fn hotspot_test_hit_targets(&self, contract: String) -> JsValue {
        if !self.mounted || contract != HOTSPOT_TEST_READBACK_CONTRACT {
            return JsValue::NULL;
        }
        BRIDGE_SHARED.with(|shared| {
            js_value_from_serializable(&shared.borrow().hotspot_test_targets)
                .unwrap_or(JsValue::NULL)
        })
    }

    #[wasm_bindgen]
    pub fn location_test_hit_targets(&self, contract: String) -> JsValue {
        if !self.mounted || contract != LOCATION_TEST_READBACK_CONTRACT {
            return JsValue::NULL;
        }
        BRIDGE_SHARED.with(|shared| {
            js_value_from_serializable(&shared.borrow().location_test_targets)
                .unwrap_or(JsValue::NULL)
        })
    }

    #[wasm_bindgen]
    pub fn pointer_down(&mut self, x: f64, y: f64, pointer_id: i32) -> JsValue {
        push_input_event(InputEvent::PointerDown { x, y, pointer_id });
        canvas2d_backend::step_if_active();
        status_value("ready")
    }

    #[wasm_bindgen]
    pub fn pointer_move(&mut self, x: f64, y: f64, is_leave: bool, pointer_id: i32) -> JsValue {
        push_input_event(InputEvent::PointerMove {
            x,
            y,
            is_leave,
            pointer_id,
        });
        canvas2d_backend::step_if_active();
        status_value("ready")
    }

    #[wasm_bindgen]
    pub fn pointer_up(&mut self, pointer_id: i32) -> JsValue {
        push_input_event(InputEvent::PointerUp { pointer_id });
        canvas2d_backend::step_if_active();
        status_value("ready")
    }

    #[wasm_bindgen]
    pub fn wheel(&mut self, delta_y: f64) -> JsValue {
        push_input_event(InputEvent::Wheel { delta_y });
        canvas2d_backend::step_if_active();
        status_value("ready")
    }

    #[wasm_bindgen]
    pub fn click(&mut self, x: f64, y: f64) -> JsValue {
        push_input_event(InputEvent::Click { x, y });
        canvas2d_backend::step_if_active();
        status_value("ready")
    }

    #[wasm_bindgen]
    pub fn set_zoom(&mut self, zoom: f64) -> JsValue {
        push_input_event(InputEvent::SetZoom { zoom });
        canvas2d_backend::step_if_active();
        status_value("ready")
    }

    #[wasm_bindgen]
    pub fn pan_to_ratio(&mut self, ratio_x: f64, ratio_y: f64) -> JsValue {
        push_input_event(InputEvent::PanToRatio { ratio_x, ratio_y });
        canvas2d_backend::step_if_active();
        status_value("ready")
    }

    #[wasm_bindgen]
    pub fn focus_selection(&mut self, kind: String, id: String, zoom: Option<f64>) -> JsValue {
        push_input_event(InputEvent::FocusSelection { kind, id, zoom });
        canvas2d_backend::step_if_active();
        status_value("ready")
    }

    #[wasm_bindgen]
    pub fn fit_world(&mut self) -> JsValue {
        push_input_event(InputEvent::FitWorld);
        canvas2d_backend::step_if_active();
        status_value("ready")
    }

    #[wasm_bindgen]
    pub fn unmount(&mut self) -> JsValue {
        self.mounted = false;
        BRIDGE_SHARED.with(|shared| {
            let mut shared = shared.borrow_mut();
            shared.mounted = false;
            #[cfg(target_arch = "wasm32")]
            {
                shared.active_canvas = None;
            }
            shared.render_state = None;
            shared.render_version += 1;
            shared.input_events.clear();
            shared.hotspot_test_targets.clear();
            shared.location_test_targets.clear();
        });
        canvas2d_backend::step_if_active();
        status_value("detached")
    }
}
