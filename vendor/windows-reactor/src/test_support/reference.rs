use super::*;

impl<T> ElementRef<T> {
    pub fn get(&self) -> Option<ObjectId> {
        self.object()
    }
}

impl ImperativeRequest {
    pub(crate) fn object(&self) -> ObjectId {
        match self {
            Self::Focus { object, .. }
            | Self::Notify { object, .. }
            | Self::InitializeWebView2 { object, .. }
            | Self::ObserveSwapChainPanel { object, .. }
            | Self::RequestSwapChainPanelFrame { object, .. }
            | Self::SetSwapChain { object, .. }
            | Self::SetNativeImageSource { object, .. }
            | Self::SelectAll { object }
            | Self::SelectRange { object, .. }
            | Self::RemoveDeleteButton { object }
            | Self::BringRepeaterItemIntoView { object, .. }
            | Self::ScrollViewport { object, .. }
            | Self::TrackScrollViewport { object, .. }
            | Self::ObserveImageScale { object, .. }
            | Self::ObserveCompositionHost { object, .. }
            | Self::RevokeObservation { object, .. }
            | Self::SetCompositionChildVisual { object, .. } => *object,
        }
    }
}
